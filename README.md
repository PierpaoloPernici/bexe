<p align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="assets/bexe-logo-dark.png"><img src="assets/bexe-logo-light.png" alt="Bexe" width="420"></picture></p>

<p align="center"><strong>Your terminal cockpit for Basalt.</strong></p>

<p align="center">Pick. Launch. Monitor.</p>

<p align="center">
  <a href="https://github.com/PierpaoloPernici/bexe/releases"><img src="https://img.shields.io/github/v/release/PierpaoloPernici/bexe" alt="Latest release"></a>
  <a href="https://github.com/PierpaoloPernici/bexe/actions/workflows/ci.yml"><img src="https://github.com/PierpaoloPernici/bexe/actions/workflows/ci.yml/badge.svg" alt="CI status"></a>
  <a href="docs/installation.md"><img src="https://img.shields.io/badge/platforms-Linux%20%7C%20Windows-blue" alt="Platforms: Linux and Windows"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MITNC--1.0-lightgrey" alt="License: MITNC-1.0"></a>
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#features">Features</a> ·
  <a href="#commands">Commands</a> ·
  <a href="#documentation">Documentation</a> ·
  <a href="https://github.com/PierpaoloPernici/bexe/releases">Releases</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

<p align="center"><img src="assets/bexe-preview.gif" alt="Bexe monitoring live Qwen4 35B inference across Home Crystallization, Stats, Hardware and Models" width="100%"></p>

Bexe is a lightweight terminal interface for [Basalt](https://github.com/jesdga95/basalt), built in Rust.

Browse configurations, launch inference servers, manage models and monitor live performance from a single terminal session.

## Quick start

Prebuilt binaries are published on [GitHub Releases](https://github.com/PierpaoloPernici/bexe/releases) for Linux `x86_64`, Linux `ARM64` and Windows `x86_64`. Serving requires a local [Basalt installation](https://basaltllm.com); building, testing and previewing work without Basalt or a GPU.

### Linux

```sh
curl -fsSL https://github.com/PierpaoloPernici/bexe/releases/latest/download/install.sh | sh
```

### Windows

```powershell
irm https://github.com/PierpaoloPernici/bexe/releases/latest/download/install.ps1 | iex
```

### First launch

When no `bexe.toml` is found, running `bexe` inside your Basalt root (`bin/basalt` or `bin/basalt.exe`) falls back to zero-configuration mode. To launch from anywhere, save a config with `bexe init`:

```sh
bexe init
bexe
```

API keys are optional: place one on the first line of `.api-key` in the Basalt root (otherwise Basalt runs unauthenticated). See the [installation guide](docs/installation.md) for version pinning, custom paths and building from source.

## Features

### Dashboard

| Tab | Description |
| --- | --- |
| **Home** | Crystallization matrix, weight placement and live inference activity |
| **Logs** | Colorized server output with scrollback and live/top/end indicators |
| **Stats** | Request history, token counts, best rates and throughput |
| **Hardware** | GPU utilization, VRAM, power, temperature, clocks and model weights |
| **Models** | Load, unload, sleep, wake and monitor models reported by Basalt |

Bexe reads runtime hardware data only from Basalt; missing readings stay unavailable. See the [dashboard guide](docs/dashboard.md).

### Crystallization

Home features a persistent hexagonal matrix that grows outward with loading progress, maps live weight placement across VRAM, peer GPU, RAM and file storage, pulses with MoE lookup rates, and clearly distinguishes measured placement from illustrative execution motion. See the [Crystallization guide](docs/crystallization.md).

### Model management

Control loaded models for the current session (`load`, `unload`, `sleep`, `wake`) with adapter grouping, RAM-parking detection (`parked_mib`) and background timeouts — plus inline configuration editing and asynchronous validation via `basalt config check`. See the [dashboard](docs/dashboard.md) and [configuration](docs/configuration.md) guides.

### Terminal integration

Bexe integrates with **Rex** and **Orca** to display live model activity, loading progress and server status directly in your terminal tabs (OSC 2 titles and OSC 7501 reports):

```text
basalt · Qwen4 · Loading 42%
basalt · Qwen4 · 125 tok/s
basalt · Generating + Loading
basalt · 3 models · Ready
```

See the [terminal integration guide](docs/terminal-integration.md) for protocol rules, multi-model summaries and opt-out settings.

## Commands

| Command | Behavior |
| --- | --- |
| `bexe` | Open the interactive picker (prints the list when noninteractive) |
| `bexe list` | Print discovered configurations and declared previews |
| `bexe run <config>` | Launch a configuration directly (dashboard on TTY, plain output on pipes) |
| `bexe run <config> -- --port 9000` | Forward extra arguments unchanged to `basalt serve` |
| `bexe init [--basalt-root <path>] [--local] [--force]` | Create a `bexe.toml` file and run a pre-flight check |
| `bexe check-update [--json]` | Check for a newer Bexe release (config-free; display only, never installs) |
| `bexe --config <path> ...` | Select an explicit `bexe.toml` file (global option) |
| `bexe --no-update-check ...` | Skip the background release update check (global option) |

Bexe checks GitHub for a newer release in the background and shows the notice in the header, caching results on a best-effort basis (24 hours, extended up to 7 days by `Retry-After`); if the cache cannot be used, later launches may check again. The manual `bexe check-update` always attempts its check. Failures are silent; disable with `update_check = "off"`, `BEXE_NO_UPDATE_CHECK=1` or `--no-update-check`. See the [configuration guide](docs/configuration.md#update-check).

**Essential shortcuts:** Picker — `↑`/`↓` select, `e` edit & validate, `/` search, `Enter` launch, `q` quit. Dashboard — `Tab`/`1`–`5` switch tabs, `M` Models, `L` Logs, `Enter`/`U`/`S` model actions, `Ctrl+C` stop (twice to force).

## Documentation

| Guide | Description |
| --- | --- |
| [Installation](docs/installation.md) | Prerequisites, architectures, install, update and build from source |
| [Configuration](docs/configuration.md) | TOML fields, discovery, authentication, editing and validation |
| [Dashboard](docs/dashboard.md) | Panels, keyboard shortcuts, plain output and model controls |
| [Crystallization](docs/crystallization.md) | Matrix lifecycle, placement colors, routing and CLI display flags |
| [Terminal integration](docs/terminal-integration.md) | Rex and Orca, OSC 2, OSC 7501 and multi-model summaries |
| [Security](SECURITY.md) | Vulnerability reporting, supported versions and security scope |
| [Development](docs/development.md) | Build, CI verification, coding agents and release preparation |

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
```

See the [development guide](docs/development.md) for verification details, coding-agent instructions and release preparation.

## License

[MIT + NO CLAUDE License (MITNC-1.0)](LICENSE)
