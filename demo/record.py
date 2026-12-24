"""Record a local release preview of Bexe with real Qwen4 traffic."""
import argparse
import json
import os
from pathlib import Path
import secrets
import shlex
import shutil
import signal
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
VHS = shutil.which("vhs") or str(ROOT / "target/demo-bin/vhs")
TAPE = ROOT / "demo/preview.tape"
ASSET = ROOT / "assets/bexe-preview.gif"
CONFIG = "basalt_config.qwen4.json"


def workload(base, key, recorder):
    http = urllib.request.build_opener(urllib.request.ProxyHandler({}))

    def api(path, body=None):
        data = json.dumps(body).encode() if body else None
        request = urllib.request.Request(base + path, data, {
            "Authorization": "Bearer " + key, "Content-Type": "application/json",
        })
        with http.open(request, timeout=30 if body else 2) as response:
            return json.load(response)

    deadline = time.monotonic() + 180
    while recorder.poll() is None and time.monotonic() < deadline:
        try:
            if api("/health").get("loaded"):
                model = api("/v1/models")["data"][0]["id"]
                break
        except urllib.error.HTTPError as error:
            if error.code != 503:
                raise
        except (urllib.error.URLError, TimeoutError):
            pass
        time.sleep(0.5)
    else:
        raise RuntimeError("Qwen4 did not become ready during the recording")

    print("Basalt ready. Sending local requests.", flush=True)
    completed = 0
    # Populate Stats before VHS starts capturing, then keep the model busy.
    warmup = [(8, 24), (60, 48), (12, 96), (90, 32)]
    live = [(65, 160), (10, 128), (100, 96), (40, 256)]
    for i, (repeats, size) in enumerate(warmup + live * 8):
        if recorder.poll() is not None:
            break
        # Vary the prefix and prompt length to exercise both prefill and decode.
        prompt = (f"Report {i}. " + "The observatory records stars, planets and galaxies. " * repeats
                  + "Write a detailed numbered field guide to 100 astronomical objects.")
        try:
            result = api("/v1/chat/completions", {
                "model": model, "messages": [{"role": "user", "content": prompt}],
                "max_tokens": size, "temperature": 0.6,
            })
        except (OSError, ValueError):
            # The tape stops Bexe while the last request may still be in flight.
            if completed >= len(warmup):
                break
            raise
        if not result.get("choices"):
            raise RuntimeError("Basalt returned no completion")
        completed += 1
        time.sleep(0.25)
    if completed < len(warmup):
        raise RuntimeError("The recorder stopped before warmup completed")
    print(f"Completed {completed} requests.", flush=True)


def record(root, work):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    key = secrets.token_hex(32)
    keyfile = work / "demo.key"
    keyfile.write_text(key)
    (work / "bexe.toml").write_text(
        f'basalt_root = {json.dumps(str(root))}\napi_key_file = {json.dumps(str(keyfile))}\nterminal = "never"\n'
    )
    command = [str(ROOT / "target/release/bexe"), "--config", "bexe.toml", "run", str(root / CONFIG),
               "--", "--host", "127.0.0.1", "--port", str(port), "--totals-file", "none"]
    (work / "launch.sh").write_text('echo $$ > bexe.pid\nexec ' + shlex.join(command) + '\n')
    env = os.environ.copy()
    env.pop("NO_COLOR", None)
    env["COLORTERM"] = "truecolor"
    with subprocess.Popen([VHS, str(TAPE)], cwd=work, env=env) as recorder:
        try:
            workload(f"http://127.0.0.1:{port}", key, recorder)
            if recorder.wait(timeout=150):
                raise RuntimeError("VHS failed")
        finally:
            if recorder.poll() is None:
                recorder.kill()
            pidfile = work / "bexe.pid"
            if pidfile.exists():
                pid = int(pidfile.read_text())
                try:
                    if Path(f"/proc/{pid}/exe").resolve() == ROOT / "target/release/bexe":
                        os.kill(pid, signal.SIGTERM)
                except ProcessLookupError:
                    pass

    gif = work / "preview.gif"
    probe = subprocess.check_output(["ffprobe", "-v", "error", "-show_entries",
        "stream=duration,nb_frames", "-of", "json", str(gif)])
    stream = json.loads(probe)["streams"][0]
    if float(stream["duration"]) < 12 or int(stream["nb_frames"]) < 24:
        raise RuntimeError("Incomplete recording, keeping the previous preview")
    gif.replace(ASSET)
    print(f"Updated {ASSET.name} ({ASSET.stat().st_size / 1e6:.1f} MB)")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--basalt-root", type=Path, default=ROOT.parent)
    root = parser.parse_args().basalt_root.resolve()
    for path in (root / CONFIG, root / "bin/basalt"):
        if not path.is_file():
            parser.error(f"Missing {path}")
    for tool in ("cargo", VHS, "ffmpeg", "ffprobe", "bash"):
        if not shutil.which(tool):
            parser.error(f"Missing {tool} on PATH")
    subprocess.run([VHS, "validate", str(TAPE)], check=True)
    subprocess.run(["cargo", "build", "--release", "--locked", "--target-dir", "target"], cwd=ROOT, check=True)
    with tempfile.TemporaryDirectory(dir=ROOT / "target", prefix="preview-") as directory:
        record(root, Path(directory))


if __name__ == "__main__":
    main()
