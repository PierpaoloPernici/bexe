# Bexe

Bexe is a cross-platform Rust terminal application for organizing, launching
and monitoring Basalt configurations. Its first milestone replaces the local
`../run.sh` workflow while preserving terminal integration.

This document is the project plan and contributor guide. The milestones below
describe planned behavior. Keep the roadmap current as features ship.

## Project boundaries

- Before changing integrations, read Basalt's AGENTS.md and CONTRIBUTING.md
  and check its implementation, documentation and tests in a local checkout.
  When available, use `../run.sh` as the migration reference.
- Keep Bexe independent. Do not modify Basalt, its configurations or the
  original launcher without explicit authorization. Invoke Basalt directly.
- Target Linux and Windows for Bexe. Local inference requires a
  compatible Basalt installation. Keep development and tests usable without
  Basalt, Rex, Orca or an NVIDIA GPU.
- Prefer portable Rust libraries and path handling. Isolate OS-specific process
  and terminal behavior. Avoid shell dependencies and hard-coded machine paths.
  Terminal integration is optional. Keep the telemetry client independent of local process
  ownership so future remote monitoring is possible.
- Update `CHANGELOG.md` under `## Unreleased` in the same change/commit for
  every user-facing change (features, behavior changes, CLI/config updates, or
  bug fixes).
- For every release, regenerate `assets/bexe-preview.gif` with
  `python3 demo/record.py` (see `demo/README.md`), review it for readability
  and private information, and include it in the release commit alongside the
  version bump, `Cargo.lock`, `README.md`, and `CHANGELOG.md`.

## Hardware data policy

**Basalt is the sole source of hardware information and runtime telemetry.**

Before Basalt starts, Bexe may optionally show generic information already
available from the OS through portable APIs, such as OS name, architecture
and system memory. This exception ends at startup. The configuration preview
may show declared device settings, clearly distinguished from detected hardware.

- Never discover inference devices, poll sensors or estimate missing hardware
  values. Do not use NVML, CUDA, vendor SDKs, nvidia-smi or equivalent utilities.
- Render the devices Basalt reports without assuming a vendor, model or count.
  Show unavailable values as unavailable, including during loading, API errors
  and missing or partial responses. Never substitute zero or local measurements.
- Apply this policy to future widgets, history, comparisons and remote sessions.

## Architecture

Start with one Rust 2024 crate. Prefer Tokio for asynchronous work, Clap for
arguments, Ratatui and Crossterm for the terminal, Serde and Reqwest for data
and HTTP, and tracing for internal diagnostics. Check portability before adding
dependencies. Introduce modules as their responsibilities become necessary.

| Module | Responsibility |
| --- | --- |
| `cli` | Parse commands and preserve forwarded arguments |
| `config` | Discover, read and summarize Basalt configurations |
| `editor` | Resolve the system editor and open a configuration file |
| `validate` | Run `basalt config check --json` and interpret its verdict |
| `launcher` | Spawn, supervise, stop and reap the server |
| `integration::terminal` | Emit titles and status reports in the current terminal (Rex and Orca) |
| `telemetry` | Read Basalt HTTP responses into typed snapshots |
| `models` | Model state, authenticated control requests and background command serialization |
| `logs` | Collect both output streams and classify log records |
| `app` | Own state and process input, lifecycle, log and telemetry events |
| `tui` | Render screens and reusable widgets from application state |
| `tui::home` | Resolve displayed model, lifecycle, telemetry sources and compact Home layout |
| `tui::crystal` | Project placement samples and animate the persistent hexagonal matrix |
| `tui::models` | Model list, selection, details and state-dependent command hints |
| `platform` | Isolate necessary OS-specific operations |

Keep rendering free of network and process operations. Run supervision and
telemetry independently of the TUI. Bound log storage and keep draining both
streams while scrolling or waiting for HTTP. Avoid speculative abstractions.

## Milestone 1 — Interactive launcher

The picker launches a supervised Basalt session in the same terminal. The
dashboard shows server logs, health and metrics. Ctrl+C requests shutdown,
a second Ctrl+C forces it, and Enter returns to the picker after exit.
Tab or Shift+Tab cycles Home, Logs, Stats, Hardware and Models. L returns to Logs from Home, Hardware or Models
and retains the Logs/Stats toggle elsewhere. Selection, scroll positions and
log collection survive panel changes.
Decode and prefill use the web console's live rates
and label previous request values when idle. Direct CLI launches (`bexe run`),
noninteractive plain output and terminal integration (Rex and Orca: model and
phase OSC 2 titles plus OSC 7501 reports with state, Base64 message and loading
progress) are implemented. Terminal reports use one shared pure presentation
rule for sessions and the picker, keep the final outcome until returning to the
picker, reset caches per session and omit unknown data.

### Commands and selection

| Command | Behavior |
| --- | --- |
| `bexe` | Open the interactive configuration picker |
| `bexe list` | Print discovered configurations |
| `bexe run <config>` | Launch the specified file directly |
| `bexe run <config> -- --port 9000` | Forward extra arguments to Basalt |

Discover `basalt_config*.json` in the Basalt root. Exclude totals files in
any naming position and unrelated JSON. Respect Basalt's JSON reader, including
UTF-8 BOM and line comments outside strings. Flag invalid configurations
without breaking discovery. Leave full engine validation to Basalt.

Show a searchable list with a preview of declared model, context, quantization,
devices, host, port and path when available. Use arrows to navigate, / to
search, Enter to launch, e to edit and q to cancel. Cancellation must leave no child or tab behind.

### Editing and validation

`e` suspends the TUI, opens the selected configuration (valid or invalid) in
the editor from `VISUAL`, then `EDITOR`, then `nano`/`vim`/`vi` (Unix) or
Notepad (Windows), and restores the terminal on exit. On close — even without
saving — the picker re-discovers configurations, preserving selection and
filter, and validates the edited file in the background with
`bin/basalt config check <config> --json` using the configured executable
and Python. The verdict (pending / valid / invalid with Basalt's details /
unavailable) is shown in the preview under the configuration path; pending
and invalid block launch, unavailable allows it when the local parse
succeeds. Validation state is keyed by path and file revision so stale
results are discarded, and no configuration is validated on picker open.
`PickerAction::Edit(PathBuf)` carries the edit request; `e` is a literal
character while searching. Respect `NO_COLOR` for verdict colors.

### Process and terminal integration

- Run the platform's Basalt executable from the Basalt root with arguments
  equivalent to `bin/basalt serve --api-key-file .api-key --config <config>`.
  Authentication is optional: omit `--api-key-file` when the key file is
  missing or its first line is empty (Basalt then runs without
  authentication), and never add it when forwarded arguments supply
  `--api-key` or `--api-key-file`. Append forwarded arguments unchanged.
  Resolve the effective host and port using Basalt's CLI, configuration
  and default precedence.
- Keep secrets out of arguments, terminal environment records, logs and diagnostics.
  Use the key file for authenticated requests when a key is configured;
  without one, telemetry and model controls run unauthenticated. Never
  commit credentials.
- Inside a supported terminal (Rex, Orca), run in the current terminal without
  opening, closing or moving tabs or windows. Emit terminal control sequences
  only when stdout is a terminal and `TERM_PROGRAM` identifies a supported host.
- Preserve OSC 2 titles (`basalt · <model> · <phase>`, multi-model summaries
  across deduplicated base models such as `basalt · Generating + Loading`,
  `basalt · 2 models active`, `basalt · 2 models loading`, and
  `basalt · 3 models · Ready`, or a generic title when the active model is
  ambiguous; `bexe · <phase>` in the picker) and OSC 7501 reports with app ID
  `log`, Base64 UTF-8 messages and always `state`, `app` and `msg`. Summarize
  terminal reports from the full snapshot before single-model Home filtering,
  deduplicating adapters and replicas onto base IDs and avoiding double
  counts. Report loading progress from `/health`, `/metrics` or current
  Basalt loading logs only for a single unambiguously identified loading base,
  truncated to whole percentages and removed when the phase changes or
  multiple models load. Use only live decode rates attributable to a single
  active base, preserve the previous status on unknown or unauthorized
  telemetry, and limit speed-only updates to once per second. Report working
  during validation, startup, loading, active or queued requests and
  unloading; idle in the picker and when Basalt confirms no activity; done on
  success; idle on intentional interruption (130 or 143); and error on other
  failures. Keep the final outcome until returning to the picker, ignore late
  samples, reset caches per session, and remove control characters and bound
  title and message lengths.
- Forward stop requests, reap the child, stop background tasks, restore the
  terminal on every exit path and propagate the server exit status locally.
  Provide plain output for noninteractive direct launches.

### Dashboard

| Widget | Source and behavior |
| --- | --- |
| Status and model | `/health` for startup, loading progress and active model, plus live activity from `/metrics` |
| Session | Effective port and locally supervised process uptime |
| Requests | Active, queued and completed requests from `/metrics` |
| Generation | Current tokens per second from `/metrics` |
| GPU and VRAM | Per-device utilization and used/total memory from `/metrics` |
| Home | Default tab showing weights or experts hex map, placement summary and live activity from `/metrics` |
| Logs | Colorized server stdout and stderr with bounded scrollback |
| Stats | Recent request table, token counts, last request, best rates and totals from `/metrics` |
| Hardware | Arrow keys select a GPU. Show 60 seconds of load, power and temperature, plus memory, clocks, traffic, system and model weights from Basalt |
| Models | Every model from `/v1/models`, live state, context, requests, errors and session-only controls |

Home uses one Crystallization matrix from startup through unload. Label aggregated
MoE routing separately from illustrative prefill and Dense execution. Unknown
placement stays neutral. Use the actual map length and never infer residency
from request hit rates. Only display KV capacity and loading percentages when
reported. Keep animation timing independent of polling and stop ticks at idle.
Support `--no-animations` and `--ascii` for the Home matrix.

Use the effective API listener. Distinguish HTTP availability from model
readiness using the health payload. Handle startup 503 responses, lazy loading,
timeouts and authentication failures without stopping the server. Keep logs
visible while metrics are unavailable. Adapt the layout to terminal size.

Follow Basalt's explicit severity markers and server labels. Respect NO_COLOR.
Logs shows a scrollbar and position indicator based on wrapped rows.
Support arrow scrolling, Home for the oldest retained line, End to resume
following and Ctrl+C to stop.

### Model controls

The Models tab is available for one or many configured models. The top boxes
(stats, graphs, requests, GPU and tabs) keep fixed positions across tabs and
states; only the content under the tab bar changes. Wide terminals use the same 50/50 horizontal split as the top panels,
narrow ones a compact vertical split. All tab contents start below a blank row
with symmetric one-character side margins; Stats uses the same 50/50 split. Arrows change
selection by server ID without HTTP requests. Enter loads an unloaded or
RAM-parked model, wakes an asleep model, and restores a permitted failed model;
U unloads and S sleeps only when the current state and request counters allow
it. Every request names the model ID explicitly and uses the API key already
used for telemetry. Loading or initialization and pending commands block other
model commands. Sleep and Unload are disabled for running or queued requests.
`parked_mib` distinguishes RAM-parked models from asleep models.

Telemetry polls authenticated `GET /v1/models` alongside health and metrics and
uses live metrics as the current-model fallback when per-model counters are
absent. Control requests run on a separate background worker with a dedicated
loading timeout; they are never retried automatically and are stopped without
waiting for an in-flight request during shutdown. Bexe does not edit
configurations, impose a default model on other clients, or make allocation
decisions itself.

## Later milestones

2. **Configuration management.** Add favorites, groups, advanced search,
   creation, duplication, editing, validation, comparison and saved preferences.
3. **Monitoring.** Add time series for Basalt-reported metrics, concurrent
   request details, session history and configuration comparisons.

## Verification

- Once the crate exists, run `cargo fmt --check`, `cargo clippy` and `cargo test`.
- Test discovery with valid, commented, malformed and totals files. Cover
  selection, cancellation, argument boundaries, paths with spaces and overrides.
- Use simulated children and terminal host responses to test status reports, exit
  codes, interruption, stream draining and terminal restoration.
- Use mock HTTP responses for startup, ready, idle, generation, missing fields,
  multiple GPUs, authorization errors and outages. Verify that absent metrics
  never trigger local hardware probes. Test narrow terminals and plain output.
- Test editing (save, cancel, terminal restoration), validation verdicts
  (valid, multiple errors, timeout, missing validator), stale-result
  discarding, launch blocking, and correction of an invalid configuration
  followed by launch. Verify against the real Basalt validator with
  temporary configurations, without modifying shipped configurations.
- Verify the complete workflow with real Basalt and supported terminals where
  available. Report which checks ran and distinguish simulated results from
  live checks.
