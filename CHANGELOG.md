# Changelog

## Unreleased

## v0.3.1

Clean exits on Unix.
Faster shutdown, stricter alias checks and `app=basalt` status reports.

### Fixed

- Local configuration parsing now rejects duplicate explicit aliases across base model entries as well as adapter entries.
- Telemetry monitor shutdown now detaches the worker thread instead of waiting for in-flight HTTP requests, and stops polling without issuing follow-up requests after shutdown is signaled.
- On Unix, closing a child process guard now kills the child's process group (`killpg`), matching Windows Job Object cleanup, so surviving descendants holding stdout or stderr pipes open no longer hang Bexe on exit or configuration validation.

### Changed

- Logs tab now styles Basalt server output with semantic colors matching Basalt's console (dim prefixes and `key=` labels, highlighted model names, startup/ready markers, request outcomes and severity lines), preserved across wrapped rows and respecting `NO_COLOR`.
- OSC 7501 status reports now identify the program as `app=basalt` instead of the generic `app=log`, so Rex and other terminals can group, filter and label Bexe sessions under their own app identity.

## v0.3.0

Never miss a new Bexe release.
Notices in the picker and dashboard header, with zero startup delay.

### Added

- Background update check at startup in the picker and dashboard headers: a minimal, non-identifying HTTPS request against the GitHub latest-release redirect with a best-effort 24-hour positive and negative cache and silent failures (concurrent launches, interrupted checks or a failed cache write may issue another background request). The cache is validated structurally on demand (rejecting symlinked directories and symlinked/reparse-point, non-regular or oversized entries, while honoring configured ancestor paths); unusable cache storage is simply not used and does not block the check. Disable with `update_check = "off"`, `BEXE_NO_UPDATE_CHECK=1`, `--no-update-check` or a `--no-default-features` build (the `update-check` Cargo feature is on by default).
- `bexe check-update [--json]`: config-free manual release check that bypasses the background cache and refreshes it; exits 0 for up-to-date and update-available alike, 1 only on check errors.
- System proxy support for the update client only; local Basalt clients keep bypassing proxies and never probe the OS certificate store.

## v0.2.3

Patched dependencies and private vulnerability reporting.

### Security

- Updated `ratatui` to 0.30, `tui-big-text` to 0.8 and `crossterm` to 0.29, replacing the vulnerable `lru` 0.12.5 used by `ratatui` 0.29 with patched `lru` 0.18.5.
- Documented vulnerability reporting, supported versions and security scope in `SECURITY.md`.

### Changed

- Updated `toml` to 1, `nix` to 0.32 on Unix and `windows-sys` to 0.101 on Windows.

## v0.2.2

Live status in every tab.
Multi-model reporting for Rex and Orca.

### Fixed

- Multi-model terminal reports avoid counting anonymous activity twice and omit misleading model names for shared queues or unloaded models.
- Rex and Orca keep confirmed loading progress when health omits the model ID, avoid stale Ready titles after unloading, and omit conflicting decode rates for the same base model.
- After editing, the terminal follows the selected configuration even when the edited file leaves the search results.
- Loading and unloading take priority over stale model failures. Terminal reports omit control-only names and avoid naming a busy model when metrics are missing.
- Plain launches recognize colored and carriage-return progress lines while preserving raw output. The ready signal clears stale loading progress.
- Rex and Orca now show `basalt · Waiting` without a model name when Basalt has no model loaded.
- Rex and Orca report `working` when Basalt confirms activity even if metrics are missing or another model has failed.

### Changed

- Multi-model terminal titles and status reports (Rex and Orca): summaries are now computed from the full snapshot across deduplicated base models (ignoring adapter counter mirroring and replicas), reporting simultaneous operations (`Generating + Loading`, `Prefill + Loading`, `Generating + Unloading`), active/loading/ready counts (`2 models active`, `2 models loading`, `3 models · Ready`), and decode rates only when attributable to a single active base.
- Configuration discovery (picker and `bexe list`) now lists `basalt_config.json` (or the configured default config) first and sorts the remaining configurations case-insensitively by filename stem.
- Expanded terminal integration (Rex and Orca): OSC 2 titles now carry the active model and phase (`basalt · Qwen4-35B · Loading 42%`, `basalt · Qwen4-35B · 125 tok/s`), while OSC 7501 reports add loading `progress`, richer states and messages for the picker, validation, startup, loading, prefill, generation, queued requests, unloading, inactivity, sleep and exit. Reports use one shared rule for TUI and plain launches, emit only live rates, preserve the last status on unknown telemetry, keep the final outcome until returning to the picker and remove control characters and enforce protocol limits.

## v0.2.1

First-class adapters.
Sharper Basalt compatibility.

### Added

- Support for Basalt adapter entries (`base` + `adapter`) and model-level adapters in configuration discovery, picker preview, search (including string, `{ "file": ... }` object, and mixed list forms), and `bexe list`.
- Grouping and styling of adapter entries under their base models in the `Models` tab and session header, with lifecycle controls disabled on adapter rows and inherited base settings (context, KV format, GPU) shown in previews and Home KV lookup.
- Inherited-socket (`listen-fd` / `--listen-fd`) detection: displays `listen-fd <fd>` and suspends HTTP telemetry, API key usage for HTTP, and model control requests while preserving logs, supervision, and terminal lifecycle reports.

### Fixed

- Aligned local adapter configuration validation with Basalt (`serve/adapters.py` and `serve/config.py`): two-pass base resolution (including forward references), unique non-empty aliases, rejection of `model` alongside `base` and disallowed engine/server keys on adapter entries, and validation of adapter item specs.
- Trimmed whitespace around `server.port` and forwarded `--port` values so quoted ports such as `" 9000 "` resolve to the configured port instead of falling back to `8080`.

## v0.2.0

See Basalt come alive.
Introducing Crystallization.

### Added

- Crystallization on the Home tab: a persistent hexagonal matrix showing adaptive half-block crystals (`--crystal-mode <auto|large|compact|glyph>`) during model loading, inference and unload, rendered with a basalt-mineral palette and molten-gold MoE routing contrast. Startup and loading progress ease smoothly at 20 FPS, while placement and aggregated MoE routing use Basalt telemetry and illustrative waves are labeled separately.
- Use `--no-animations` to disable timed effects and `--ascii` for alternative matrix glyphs. Keys `1` through `5` select dashboard tabs directly.

- Orca support in terminal integration: when Bexe runs inside Orca (`TERM_PROGRAM=Orca`), it emits the same OSC 2 titles and OSC 7501 status reports as inside Rex. Hosts are recognized case-insensitively.

### Changed

- Renamed the `rex` configuration key to `terminal` (module `integration::terminal`). Existing `bexe.toml` files using `rex` keep working.

### Removed

- macOS build targets (`aarch64-apple-darwin`, `x86_64-apple-darwin`) and the Darwin branch of `install.sh`: Basalt does not run on macOS, so Bexe targets Linux and Windows only.

## v0.1.1

### Changed

- Bexe now starts Basalt without authentication when the API key file is missing or its first line is blank. Keep the listener on localhost if you run without a key.
- `bexe init` reports when the server will run without authentication.

### Fixed

- Telemetry and model controls now use the same credentials as Basalt when you forward `--api-key-file` or `--api-key`. Without a key, they omit the HTTP `Authorization` header.

## v0.1.0

- Browse, edit and validate Basalt configurations from the terminal, or launch a configuration directly with `bexe run`.
- Monitor logs, request statistics and hardware metrics, and manage models from the dashboard.
- Install Bexe on Linux, macOS or Windows and set up a local configuration with `bexe init`.
