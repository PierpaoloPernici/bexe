<p align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="assets/bexe-logo-dark.png"><img src="assets/bexe-logo-light.png" alt="Bexe" width="420"></picture></p>

<p align="center"><strong>Your terminal cockpit for Basalt.</strong></p>

<p align="center">Pick. Launch. Monitor.</p>

<p align="center"><img src="assets/bexe-preview.gif" alt="Bexe monitoring live Qwen4 35B inference across Home Crystallization, Stats, Hardware and Models" width="100%"></p>

Bexe is a lightweight terminal UI written in Rust for launching and monitoring [Basalt](https://github.com/jesdga95/basalt) inference servers.

Browse configurations, preview model settings, launch inference servers and monitor live performance — all without leaving your terminal.

- Interactive configuration picker
- Crystallization, a persistent Home matrix for loading, placement and inference
- Live prefill and decode throughput
- GPU and VRAM monitoring
- Real-time server logs and request statistics
- Live model loading, sleep, wake and unload controls
- Graceful server shutdown
- Script-friendly CLI
- Optional terminal integration with Rex and Orca

## Quick start

Install the latest prebuilt binary:

**Linux**

```sh
curl -fsSL https://github.com/PierpaoloPernici/bexe/releases/latest/download/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://github.com/PierpaoloPernici/bexe/releases/latest/download/install.ps1 | iex
```

Pin a release with `BEXE_VERSION=v0.2.1` or set a custom destination with `BEXE_INSTALL_DIR=...`. Alternatively, build from source from the repository root with Rust 1.88 or newer:

```sh
cargo install --locked --path .
```

Bexe targets Linux and Windows. You can build, test and preview
configurations without Basalt, Rex, Orca or a GPU. Serving requires a working local
[Basalt installation](https://basaltllm.com) on supported hardware and an OS
supported by Basalt (Linux or Windows).

### Onboarding

Run `bexe` directly inside your Basalt root — when `bin/basalt` (or `bin/basalt.exe` on Windows) exists in the current directory, Bexe works with zero configuration.

To launch from anywhere, run `bexe init` to save `~/.config/bexe/bexe.toml` (or `%APPDATA%\bexe\bexe.toml` on Windows):

```sh
bexe init
```

Pass `--local` to write `./bexe.toml`, `--basalt-root <path>` to configure non-interactively, or `--force` to overwrite an existing file (or copy [bexe.example.toml](bexe.example.toml) manually).

API keys are optional. To authenticate, put your API key on the first line of `.api-key` in the Basalt root and keep the file private (`chmod 600 .api-key` on Unix) and outside version control. When the file is missing or its first line is empty, Bexe starts Basalt without authentication (Basalt warns if the listener is reachable from other devices).

Run `bexe list` to check discovery (by default Bexe looks for `basalt_config*.json` in the Basalt root), then launch the picker:

```sh
bexe
```

Select a configuration with the arrow keys and press Enter. To skip the
picker and override the port for one session, run

```sh
bexe run basalt_config.json -- --port 9000
```

## Commands

| Command | Behavior |
| --- | --- |
| `bexe` | Open the interactive configuration picker (prints the list if not attached to a TTY) |
| `bexe list` | Print discovered configurations and their declared previews |
| `bexe run <config>` | Launch the specified Basalt configuration directly |
| `bexe run <config> -- --port 9000` | Forward extra arguments unchanged to `basalt serve` |
| `bexe init [--basalt-root <path>] [--local] [--force]` | Create a `bexe.toml` file (user config dir by default, or `./bexe.toml` with `--local`) and run a pre-flight check |
| `bexe --config <path> ...` | Use a specific `bexe.toml` file (global option) |

For `bexe run`, relative configuration paths are searched in the current
directory, then `config_dir`, then `basalt_root`. Absolute paths work directly.


- When stdin and stdout are terminals, Bexe opens the supervised dashboard directly and exits with Basalt's exit status.
- When noninteractive (piped or redirected), Bexe runs in plain mode, streaming both stdout and stderr directly and propagating the server exit status.
- The effective API host and port come from forwarded CLI flags (`--host`, `--port`), then the configuration file, then Basalt's default port (`8080`).

## Dashboard and controls

During a session, the dashboard renders loading progress and active model status from `/health`, live decode and prefill rates (labeling previous request values when idle), active/queued/total requests, per-device GPU and VRAM meters reported by `/metrics`, bounded colorized server logs, and a **Stats** panel with a recent requests table, token counts, best rates, and totals. **Hardware** shows 60 seconds of per-device load, power and temperature, plus memory, clocks, PCIe traffic, system information and model weights. Missing samples leave gaps. The **Models** panel lists every model reported by `/v1/models`, including single-model configurations, and shows live state, context, requests and loading errors. The top graphs, request summary, GPU panel and tab bar stay fixed across all tabs. Tab contents keep a blank row under the tab bar and symmetric one-character side margins; Stats uses the same 50/50 horizontal split as Decode/Prefill and the GPU panel, and Models uses the same split on wide terminals (compact vertical layout on narrow ones). Success confirmations expire, while errors stay available. Bexe respects `NO_COLOR`.

Bexe reads hardware data only from Basalt. Missing readings stay unavailable.

### Crystallization

Home opens with a faint hexagonal matrix. Six cells around the center form the
Basalt mark. The matrix grows outward with the reported weight loading progress.
A moving front without a percentage means progress is unknown. The center lights
when Basalt confirms readiness. A new request takes priority over that transition.
The idle layout stays still. Unloading dissolves the structure and a failed model
briefly flashes red. Neither effect indicates a measured time remaining.

Read the two labels above the matrix independently.

- **Live weight placement** uses the displayed model's `/metrics` map. Copper indicates
  VRAM, blue-grey a peer GPU, charcoal RAM and yellow file storage. A sample can
  cover several layer-expert pairs or a range of weight bytes. Smaller windows
  group adjacent samples and show a tier only when it has a majority. Mixed,
  unknown and unsampled cells stay neutral. Request hit rates never determine placement.
- **Routing aggregated** uses Basalt's MoE lookup rates. Orange intensity reflects
  relative activity within a sample window. The pulse is an animation of those
  rates. Individual flashes do not identify token events.
- **Illustrative** marks prefill waves, Dense decode sweeps and fallback motion
  when routing is missing. These indicate the execution phase. They do not
  identify an executing layer or a measured expert. Missing placement remains neutral.

When space permits, the footer shows model and memory details. KV usage counts
tokens held by running requests. Capacity appears only when Basalt reports it.
`KV config` is the declared cache format, independent of weight quantization.
The matrix follows the displayed model even when overall throughput includes
other loaded models.

```sh
bexe --no-animations
bexe --crystal-mode compact
bexe run basalt_config.json --ascii --no-animations -- --port 9000
```

`--crystal-mode <auto|large|compact|glyph>` controls the crystal renderer (`auto` selects large 5×6 half-block crystals on spacious terminals, compact 3×4 on medium ones, and single-cell glyphs on narrow ones).
`--no-animations` keeps measured updates and disables timed effects.
`--ascii` replaces the Home matrix glyphs for fonts without hexagons.
All three options belong before the forwarding separator. Bexe uses terminal color
hints for RGB, indexed and basic palettes. Set `NO_COLOR=1` for monochrome.
Animation frames run independently of HTTP polling and stop when Home is hidden.

**Picker**

| Key | Action |
| --- | --- |
| `↑` / `↓` | Move selection |
| `e` | Edit selected configuration in the system editor, then validate it |
| `PgUp` / `PgDn` | Scroll the preview (all validation errors stay reachable) |
| `/` | Enter search mode (`Enter` applies filter, `Esc` closes search; `e` is a literal character here) |
| `Enter` | Launch selected configuration |
| `q` / `Esc` / `Ctrl+C` | Cancel and exit |

### Editing and validation

Pressing `e` suspends the picker and opens the selected configuration — valid or invalid — in the system editor, chosen from `VISUAL`, then `EDITOR`, then `nano` / `vim` / `vi` on Linux or Notepad on Windows. Editors with arguments (for example `EDITOR="code --wait"`) are supported, and paths with spaces are passed as a single argument. When the editor closes, even without saving, Bexe re-reads the configurations (keeping the selection and filter) and runs Basalt's own validator in the background:

```sh
bin/basalt config check <config> --json
```

using the configured `basalt_exe` and `python`. The verdict appears in the preview, under the configuration path: `◌ Validating…` while it runs, `✓ Configuration valid` (green) on success, `✗ N validation errors` (red) with Basalt's per-setting details on failure, or `⚠ Validation unavailable` (yellow) when the validator cannot run (for example an older Basalt without `config check`, a missing interpreter, or a timeout). A pending or invalid verdict blocks `Enter`; an unavailable verdict still allows launching when the local parse succeeds. Validation is never run for every configuration on picker open. Bexe never rewrites configuration files itself.

**Dashboard**

| Key | Action |
| --- | --- |
| `Tab` / `Shift+Tab` | Cycle **Home → Logs → Stats → Hardware → Models → Home**, in either direction |
| `1`–`5` | Select Home, Logs, Stats, Hardware or Models |
| Arrow keys in Hardware | Select the previous or next GPU |
| `M` | Open **Models** directly |
| `L` | Return to **Logs** from Home, Hardware or Models. It toggles Logs and Stats elsewhere |
| `↑` / `↓` | Scroll logs, or select a model in Models without contacting the server |
| `PgUp` / `PgDn` | Scroll logs or the selected model's details |
| `Home` | Jump to the oldest retained log line |
| `End` | Resume following live logs |
| `Enter` | Load, wake or restore the selected model in Models |
| `U` / `S` | Unload or sleep the selected model when its state permits |
| `Ctrl+C` | Request shutdown of the whole server (press a second time to force stop) |
| `Enter` / `Esc` / `q` | Return to the picker (or exit after `bexe run`) once stopped |

In **Logs**, the scrollbar on the right tracks the visible rows, including
wrapped lines. The tab bar shows `↑ TOP` at the oldest retained line, a
percentage while browsing, `● LIVE` when following new output and `↓ END`
at the bottom after the server exits.

Models are controlled only for the current session; Bexe does not rewrite the
configuration or choose a default model for other clients. Every command names
the selected server ID explicitly:

| Action | Basalt endpoint |
| --- | --- |
| Load / restore a parked model | `POST /v1/load` |
| Unload | `POST /v1/unload` |
| Sleep | `POST /sleep` |
| Wake | `POST /wake` |

The request body is `{"model": "MODEL_ID"}`. Sleep and Unload are disabled
while the selected model has running or queued requests. Loading, initialization
and pending commands block other model commands, as in Basalt's web console.
`parked_mib` identifies models parked in RAM. Commands run in the background
with the same authentication as the server; loading has a separate 30-minute
timeout, while telemetry retains its 750 ms timeout. Outcomes are confirmed by
subsequent Basalt status responses, not by changing the configuration or
assuming a local allocation decision.

## Configuration

Bexe looks for configuration in the following order:

1. `--config <path>`
2. `./bexe.toml`
3. `./bexe/bexe.toml`
4. User config directory (`$XDG_CONFIG_HOME/bexe/bexe.toml`, defaulting to `~/.config/bexe/bexe.toml` on Linux, or `%APPDATA%\bexe\bexe.toml` on Windows)
5. Zero-config fallback when `bin/basalt` (`bin/basalt.exe` on Windows) exists in the current directory

Use `bexe --config /path/to/bexe.toml list` to select a file explicitly.

Relative `basalt_root` paths start at the TOML file's directory (default
`..`). Relative executable, configuration and key file paths start at
`basalt_root`.

| Field | Description |
| --- | --- |
| `basalt_root` | Working directory used when spawning Basalt |
| `basalt_exe` | Basalt executable path (default: `bin/basalt` or `bin/basalt.exe` on Windows) |
| `default_config` | Accepted but currently has no effect on selection or launch |
| `config_dir` | Directory scanned for Basalt configuration files |
| `config_pattern` | Glob pattern for configuration discovery (`totals` files are excluded) |
| `api_key_file` | Path passed to `--api-key-file` and read for authenticated telemetry and model-control requests only when it holds a key; omitted when missing or empty, so Basalt runs without authentication |
| `python` | Optional override passed as `--python` to Basalt |
| `terminal` | Terminal status reporting mode: `auto` (default), `always`, or `never`. The legacy key `rex` is still accepted |

Bexe discovers JSON files matching `config_pattern` (default `basalt_config*.json`) and excludes `totals` files in any naming position. Its reader accepts UTF-8 BOMs and `//` line comments outside strings, and flags invalid configurations without stopping discovery. Full engine validation is left to Basalt.

Forwarded `--api-key-file` or `--api-key` overrides the configured key for both Basalt and the dashboard. Relative key file paths resolve from the Basalt root. Without a key, Bexe omits the HTTP `Authorization` header.

**Security:** keep API keys in `api_key_file`. Do not put API keys in Basalt JSON configurations or command-line arguments. Bexe forwards extra arguments and displays server output. Review logs before sharing them.

## Terminal integration

Terminal integration is optional and runs strictly inside the current terminal. Bexe never opens, closes, or moves terminal tabs or windows.

Bexe recognizes Rex and Orca through `TERM_PROGRAM` (case-insensitive). Both use the same OSC Program Status Protocol. Bexe sends titles and status reports only when standard output is a terminal and reporting is enabled. Redirecting stdout to a file or pipe suppresses these sequences even with `terminal = "always"`.

- **OSC 2 titles:** `basalt · <model> · <phase>` during a single-model session (for example `basalt · Qwen4-35B · Loading 42%` or `basalt · Qwen4-35B · 125 tok/s`), multi-model summaries across deduplicated base models (`basalt · Generating + Loading`, `basalt · Prefill + Loading`, `basalt · 2 models active`, `basalt · 2 models loading`, `basalt · 3 models · Ready`), or a generic `basalt · <phase>` title when the active model is ambiguous. The picker uses `bexe · <phase>` titles such as `bexe · Choose a configuration` and validation verdicts.
- **OSC 7501 Program Status Protocol** (`app=log`, Base64 UTF-8 messages, always with `state`, `app` and `msg`; loading reports add `progress` 0–100 only when a single loading model has a confirmed percentage):
  - `idle` in the picker (`Choose a configuration`, `Configuration valid`, `Configuration invalid`, `Validation unavailable`) and when Basalt confirms no activity (`<model> ready`, `<N> models ready`, `Model sleeping`, `Waiting for requests`).
  - `working` for validation, startup (`Starting Basalt` with the listening address), confirmed model loading (`Loading <model> · 42%`, `<N> models loading`), mixed active and transition states (`Generating · Loading B 42%`, `Processing prompt · Loading B`, `Generating · Unloading B`), prompt processing, generation with an attributable live rate (`Generating · 125 tok/s`), multiple active bases (`<N> models active`), multiple active or queued requests (`2 active · 3 queued`) and unloading (`Unloading model`).
  - `done` when Basalt exits with code `0` (`The server stopped`).
  - `idle` on intentional interruption (`Stopped (Ctrl+C)` for 130, `Stopped (SIGTERM)` for 143).
  - `error` on start failures (`Failed to start server`) or other non-zero exit codes (`Server exited with code 1`).

Loading percentages prefer `/health`, then `live.load.percent` from `/metrics`, then a current Basalt loading log line; values are truncated to whole percentages and `progress` is removed when the phase changes, multiple models are loading, or no valid percentage is available. Adapters and replicas are deduplicated onto their base model ID, and sleeping, parked-in-RAM, loading, failed and unloaded models are excluded from ready counts. Only live rates attributable to a single active base are reported, never aggregated multi-model rates, previous requests or invented counters. Confirmed activity keeps the session working even when `/metrics` is missing or another model has failed. If activity is unknown or telemetry is unauthorized, Bexe preserves the previous status. The final outcome stays until the user returns to the picker. Control characters are removed from titles and messages, and title/message lengths respect the protocol limits. Set `terminal = "never"` in `bexe.toml` to disable all terminal escape sequences.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets
cargo test
```

**Coding agents:** read [AGENTS.md](AGENTS.md) before changing Bexe. It documents project boundaries, the hardware telemetry policy, architecture, and verification rules.

### Preparing a release

Record user-visible changes under `## Unreleased` in [CHANGELOG.md](CHANGELOG.md).
Before tagging, rename that heading to match the tag exactly (for example,
`## v0.1.1`) and add a fresh `## Unreleased` above it. Commit the changelog
before creating the tag. GitHub Releases uses that version's section followed
by the automatically generated notes.

Before tagging a release, run `python3 demo/record.py` on the inference machine
to refresh [the README animation](assets/bexe-preview.gif) with live Qwen4 35B
metrics. See [the VHS recording guide](demo/README.md) for prerequisites.

## License

[MIT + NO CLAUDE License (MITNC-1.0)](LICENSE)
