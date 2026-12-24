# Release preview

Run this on the Linux inference machine after updating the Bexe version and
before committing the release.

```sh
python3 demo/record.py
```

The recorder expects Basalt in the parent directory. For a separate checkout,
use `python3 demo/record.py --basalt-root /path/to/basalt`.

Install [VHS 2](https://github.com/charmbracelet/vhs) (tested with 2.0.1),
FFmpeg with ffprobe, Noto Sans Mono, Bash, Python 3 and the Rust toolchain.
The recorder looks for VHS on PATH, then in `target/demo-bin/vhs`.
The local Basalt installation must be able to serve
`basalt_config.qwen4.json` with the Qwen4 35B model pack. Free enough memory
to run that configuration before recording. This is a local release step
and requires no GPU on CI.

The recorder builds the locked release binary, launches a separate Bexe
session on loopback with a temporary key, and sends synthetic astronomy
prompts to the local model. Basalt's lifetime counters are disabled for this
session. The displayed telemetry comes from live inference.

Edit [preview.tape](preview.tape) to change the timing or terminal size.
The tape hides startup, four warmup requests and shutdown.
It visits Home (Crystallization), Stats, Hardware and Models before returning to Home. To check the tape without loading the model, run
`vhs validate demo/preview.tape`.

Review the generated [GIF](../assets/bexe-preview.gif) for readability and
private information, then include it with the release commit. The recorder
does not publish, tag or push anything.
