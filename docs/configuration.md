[← Back to README](../README.md)

# Configuration

Bexe reads optional TOML settings for locating Basalt, discovering `basalt_config*.json` files, configuring authentication, and toggling terminal integration. It also supports editing and validating Basalt configurations directly from the picker.

## Configuration resolution order

Bexe looks for configuration in the following order:

1. `--config <path>` (global option, e.g. `bexe --config /path/to/bexe.toml list`)
2. `./bexe.toml`
3. `./bexe/bexe.toml`
4. User config directory (`$XDG_CONFIG_HOME/bexe/bexe.toml`, defaulting to `~/.config/bexe/bexe.toml` on Linux, or `%APPDATA%\bexe\bexe.toml` on Windows)
5. Zero-config fallback when `bin/basalt` (`bin/basalt.exe` on Windows) exists in the current directory

Relative `basalt_root` paths start at the TOML file's directory (default `..`). Relative executable, configuration and key file paths start at `basalt_root`.

## TOML fields

See [bexe.example.toml](../bexe.example.toml) for a starting template.

| Field | Description |
| --- | --- |
| `basalt_root` | Working directory used when spawning Basalt |
| `basalt_exe` | Basalt executable path (default: `bin/basalt` or `bin/basalt.exe` on Windows) |
| `default_config` | Default configuration path; prioritized first in discovery sorting (alongside `basalt_config.json`), followed by remaining files sorted case-insensitively by filename stem |
| `config_dir` | Directory scanned for Basalt configuration files |
| `config_pattern` | Glob pattern for configuration discovery (`totals` files are excluded) |
| `api_key_file` | Path passed to `--api-key-file` and read for authenticated telemetry and model-control requests only when it holds a key; omitted when missing or empty, so Basalt runs without authentication |
| `python` | Optional override passed as `--python` to Basalt |
| `terminal` | Terminal status reporting mode: `auto` (default), `always`, or `never`. The legacy key `rex` is still accepted |

## Discovery rules

- Bexe discovers JSON files matching `config_pattern` (default `basalt_config*.json`) inside `config_dir`.
- `totals` files are excluded in any naming position.
- `basalt_config.json` (case-insensitive) and the configured `default_config` are listed first; the remaining configurations are sorted case-insensitively by filename stem.
- The reader accepts UTF-8 BOMs and `//` line comments outside strings.
- Malformed files remain visible and editable in the picker without stopping discovery. Full engine validation is left to Basalt.

## Authentication and security

- API keys are optional. Place your key on the first line of `api_key_file` (default `.api-key` in the Basalt root) and keep it private (`chmod 600 .api-key` on Unix) and outside version control.
- When the file is missing or its first line is empty, Bexe omits `--api-key-file` and starts Basalt without authentication.
- Forwarded `--api-key-file` or `--api-key` overrides the configured key for both Basalt and the dashboard. Relative key file paths resolve from the Basalt root.
- Without a key, Bexe omits the HTTP `Authorization` header.

**Security:** keep API keys in `api_key_file`. Do not put API keys in Basalt JSON configurations or command-line arguments. Bexe forwards extra arguments and displays server output; review logs before sharing them.

## Picker shortcuts

| Key | Action |
| --- | --- |
| `↑` / `↓` | Move selection |
| `e` | Edit selected configuration in the system editor, then validate it |
| `PgUp` / `PgDn` | Scroll the preview (all validation errors stay reachable) |
| `/` | Enter search mode (`Enter` applies filter, `Esc` closes search; `e` is a literal character here) |
| `Enter` | Launch selected configuration |
| `q` / `Esc` / `Ctrl+C` | Cancel and exit |

## Editing and validation

Pressing `e` suspends the picker and opens the selected configuration — valid or invalid — in the system editor, chosen from `VISUAL`, then `EDITOR`, then `nano` / `vim` / `vi` on Linux or Notepad on Windows. Editors with arguments (for example `EDITOR="code --wait"`) are supported, and paths with spaces are passed as a single argument.

When the editor closes — even without saving — Bexe re-reads the configurations (preserving selection and filter) and runs Basalt's own validator in the background:

```sh
bin/basalt config check <config> --json
```

using the configured `basalt_exe` and `python`. The verdict appears in the preview, under the configuration path:

| Verdict | Meaning | Launch allowed? |
| --- | --- | --- |
| `◌ Validating…` | Background validation is running | No |
| `✓ Configuration valid` (green) | Basalt accepted the configuration | Yes |
| `✗ N validation errors` (red) | Basalt reported per-setting errors | No |
| `⚠ Validation unavailable` (yellow) | Validator could not run (e.g. older Basalt without `config check`, missing interpreter, or timeout) | Yes, if local parsing succeeds |

Validation is never run for every configuration on picker open. Bexe never rewrites configuration files itself.

## Related guides

- [Installation](installation.md) — installing Bexe and first launch
- [Dashboard](dashboard.md) — session tabs, shortcuts and model controls
- [Terminal integration](terminal-integration.md) — `terminal` mode and Rex/Orca reports
