[← Back to README](../README.md)

# Terminal integration

Terminal integration is optional and runs strictly inside the current terminal. Bexe never opens, closes, or moves terminal tabs or windows.

## Supported terminals and gating

Bexe recognizes **Rex** and **Orca** through `TERM_PROGRAM` (case-insensitive). Both use the same OSC Program Status Protocol.

Bexe emits titles and status reports only when:

- standard output is a terminal (redirecting stdout to a file or pipe suppresses sequences even with `terminal = "always"`), and
- reporting is enabled (`terminal = "auto"` or `"always"` in `bexe.toml`).

Set `terminal = "never"` in `bexe.toml` to disable all terminal escape sequences. The legacy `rex` key is still accepted.

## OSC 2 titles

- **Picker:** `bexe · <phase>` (for example `bexe · Choose a configuration`, `bexe · Validating configuration`, `bexe · Configuration valid`).
- **Single-model session:** `basalt · <model> · <phase>` (for example `basalt · Qwen4-35B · Loading 42%` or `basalt · Qwen4-35B · 125 tok/s`).
- **Multi-model summaries** across deduplicated base models:
  - `basalt · Generating + Loading`
  - `basalt · Prefill + Loading`
  - `basalt · Generating + Unloading`
  - `basalt · 2 models active`
  - `basalt · 2 models loading`
  - `basalt · 3 models · Ready`
- **Ambiguous active model:** generic `basalt · <phase>` title without an uncertain model name.

## OSC 7501 Program Status Protocol

Every record uses `app=basalt`, Base64 UTF-8 `msg`, and always includes `state`, `app` and `msg`. Loading reports add `progress` (`0`–`100`) only when a single loading model has a confirmed percentage.

| State | When emitted | Example messages |
| --- | --- | --- |
| `idle` | Picker and confirmed inactivity | `Choose a configuration`, `Configuration valid`, `Configuration invalid`, `Validation unavailable`, `<model> ready`, `<N> models ready`, `Model sleeping`, `Waiting for requests` |
| `working` | Validation, startup, transitions and active/queued work | `Starting Basalt · serving on http://localhost:8080`, `Loading <model> · 42%`, `<N> models loading`, `Generating · Loading B 42%`, `Processing prompt · Loading B`, `Generating · Unloading B`, `Processing prompt`, `Generating · 125 tok/s`, `<N> models active`, `2 active · 3 queued`, `Unloading model` |
| `done` | Basalt exits with code `0` | `The server stopped` |
| `idle` | Intentional interruption (`130` or `143`) | `Stopped (Ctrl+C)`, `Stopped (SIGTERM)` |
| `error` | Start failures or other non-zero exit codes | `Failed to start server`, `Server exited with code 1` |

## Progress, multi-model counts and edge cases

- **Loading progress precedence:** `/health`, then `live.load.percent` from `/metrics`, then a current Basalt loading log line. Values are truncated to whole percentages (`0`–`100`), never interpolated, and `progress` is removed when the phase changes, multiple models are loading, or no valid percentage is available.
- **Deduplication:** adapters and replicas are deduplicated onto their base model ID. Sleeping, parked-in-RAM, loading, failed and unloaded models are excluded from ready counts. Summaries are computed from the full snapshot before single-model Home filtering.
- **Rates:** only live decode rates attributable to a single active base are reported — never aggregated multi-model rates, previous requests or invented counters.
- **Partial and unauthorized telemetry:** confirmed activity keeps the session working even when `/metrics` is missing or another model has failed. If activity is unknown or telemetry is unauthorized, Bexe preserves the previous status.
- **Rate limiting and locking:** speed-only updates are limited to once per second, while phase, model, count, progress and exit changes emit immediately. The final outcome stays until the user returns to the picker; late samples are ignored and caches reset per session.
- **Sanitization and bounds:** control characters are stripped from titles and messages, and title/message lengths respect protocol limits on UTF-8 boundaries.

## Related guides

- [Configuration](configuration.md) — `terminal` setting in `bexe.toml`
- [Dashboard](dashboard.md) — interactive and plain launch behavior
