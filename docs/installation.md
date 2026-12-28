[← Back to README](../README.md)

# Installation

Install prebuilt Bexe binaries on Linux or Windows, or build from source with Rust 1.88 or newer.

## Prerequisites

- **Operating system:** Linux or Windows.
- **Building, testing and previewing:** works without Basalt, Rex, Orca or a GPU.
- **Serving models:** requires a working local [Basalt installation](https://basaltllm.com) on supported hardware and an OS supported by Basalt.
- **Building from source:** Rust 1.88 or newer.

## Supported release architectures

Prebuilt binaries are published on [GitHub Releases](https://github.com/PierpaoloPernici/bexe/releases) for:

| Platform | Target |
| --- | --- |
| Linux `x86_64` | `x86_64-unknown-linux-musl` |
| Linux `ARM64` | `aarch64-unknown-linux-musl` |
| Windows `x86_64` | `x86_64-pc-windows-msvc` |

## Install prebuilt binaries

**Linux**

```sh
curl -fsSL https://github.com/PierpaoloPernici/bexe/releases/latest/download/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://github.com/PierpaoloPernici/bexe/releases/latest/download/install.ps1 | iex
```

You can also download archives directly from [GitHub Releases](https://github.com/PierpaoloPernici/bexe/releases).

### Pin a version or custom destination

Pin a specific release with `BEXE_VERSION=v0.2.3` or set a custom destination directory with `BEXE_INSTALL_DIR=...`.

**Linux**

```sh
BEXE_VERSION=v0.2.3 BEXE_INSTALL_DIR="$HOME/.local/bin" \
  sh -c "$(curl -fsSL https://github.com/PierpaoloPernici/bexe/releases/latest/download/install.sh)"
```

**Windows (PowerShell)**

```powershell
$env:BEXE_VERSION = "v0.2.3"
$env:BEXE_INSTALL_DIR = "$env:LOCALAPPDATA\bexe\bin"
irm https://github.com/PierpaoloPernici/bexe/releases/latest/download/install.ps1 | iex
```

### Updating

Re-run the installer command to upgrade to the latest release (or to a new `BEXE_VERSION`).

Bexe also notifies you about new releases at startup: a background check runs at startup with a best-effort 24-hour cache and shows a notice in the header. Disable it with `update_check = "off"`, `BEXE_NO_UPDATE_CHECK=1` or `--no-update-check`, and check manually with `bexe check-update`. See the [configuration guide](configuration.md#update-check).

## Build from source

From the repository root, with Rust 1.88 or newer:

```sh
cargo install --locked --path .
```

The default build includes the update check (`update-check` Cargo feature). For a TLS-free build without any update-check dependencies:

```sh
cargo install --locked --path . --no-default-features
```

## First launch

### Inside your Basalt root (zero-config fallback)

If no `bexe.toml` is found during configuration lookup and `bin/basalt` (or `bin/basalt.exe` on Windows) exists in the current directory, Bexe falls back to zero-configuration mode and runs against the current directory:

```sh
bexe
```

### From anywhere with `bexe init`

To launch Bexe from any directory, save `~/.config/bexe/bexe.toml` (or `%APPDATA%\bexe\bexe.toml` on Windows) with:

```sh
bexe init
```

- Pass `--local` to write `./bexe.toml`.
- Pass `--basalt-root <path>` to configure non-interactively.
- Pass `--force` to overwrite an existing file.
- Alternatively, copy [bexe.example.toml](../bexe.example.toml) manually.

### Optional authentication

API keys are optional. To authenticate, put your API key on the first line of `.api-key` in the Basalt root and keep the file private (`chmod 600 .api-key` on Unix) and outside version control. When the file is missing or its first line is empty, Bexe starts Basalt without authentication (Basalt warns if the listener is reachable from other devices).

### Verify discovery and launch

Check discovered configurations with `bexe list` (by default Bexe looks for `basalt_config*.json` in the Basalt root), then open the picker:

```sh
bexe list
bexe
```

Select a configuration with the arrow keys and press `Enter`. To skip the picker and override the port for one session:

```sh
bexe run basalt_config.json -- --port 9000
```

## Related guides

- [Configuration](configuration.md) — `bexe.toml` fields, discovery, authentication and validation
- [Dashboard](dashboard.md) — tabs, shortcuts, plain output and model controls
- [Development](development.md) — building, testing and preparing releases
