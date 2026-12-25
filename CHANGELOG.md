# Changelog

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
