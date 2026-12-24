# Changelog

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
