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
| `update_check` | Background release update check: `auto` (default) or `off` |

## Discovery rules

- Bexe discovers JSON files matching `config_pattern` (default `basalt_config*.json`) inside `config_dir`.
- `totals` files are excluded in any naming position.
- `basalt_config.json` (case-insensitive) and the configured `default_config` are listed first; the remaining configurations are sorted case-insensitively by filename stem.
- The reader accepts UTF-8 BOMs and `//` line comments outside strings.
- Malformed files remain visible and editable in the picker without stopping discovery. Full engine validation is left to Basalt.

## Update check

Bexe checks GitHub for a newer Bexe release at startup and shows a short notice in the picker and dashboard header when one is available.

- **Background request surface:** background checks make at most one HTTPS `GET` to `https://github.com/PierpaoloPernici/bexe/releases/latest` per 24 hours (positive *and* negative results are cached in `$XDG_CACHE_HOME/bexe/update-check.toml`, falling back to `~/.cache/bexe/update-check.toml`, or `%LOCALAPPDATA%\bexe\update-check.toml` on Windows). This 24-hour limit and the cache apply to background checks only; manual `bexe check-update` bypasses the cache read and refreshes it. A failed background check's server `Retry-After` (delta-seconds only; HTTP-date values are ignored) can extend the negative cache up to 7 days. The request carries no identifiers, cookies or API keys, uses the `bexe` user agent and never follows redirects or installs anything. Failures are silent.
- **Cache and locking (background only):** the app cache directory and its entries are validated before any cache read, lock or write: symlinked directories, linked or oversized cache entries and other unusable entries are rejected (never followed, replaced or fetched over), and background fetching is skipped without a usable absolute cache directory (nothing can be reserved, so nothing is requested). Ancestor components of the cache path are honored as configured, so legitimate symlinked home or cache locations keep working. Within one cache directory only one background check runs at a time: the winner reserves a negative entry before fetching — so even an interrupted check suppresses requests for the rest of the window — and others skip while the stable `update-check.lock` file holds a nonblocking exclusive OS lock, which is released automatically when the holding process exits.
- **Disabling (disable wins):** any of `update_check = "off"` in `bexe.toml`, `BEXE_NO_UPDATE_CHECK=1` in the environment, or the global `--no-update-check` flag disables the background check. A `--no-default-features` build compiles the check out entirely (TLS-free). `bexe check-update` works under every opt-out: it is config-free, bypasses the cache read and refreshes the cache; in a `--no-default-features` build it reports that the check is not compiled in and exits 1.
- **Proxies:** the update client honors the system proxy (`HTTPS_PROXY`/`ALL_PROXY`/`NO_PROXY` in the exact uppercase/lowercase spellings, plus the Windows WinINET registry settings). Local Basalt clients always bypass proxies. PAC/WPAD auto-configuration, Linux desktop proxy settings and NTLM/Negotiate proxy auth are not supported: in those environments the check fails silently and caches the failure for 24 hours.
- **Manual check:** `bexe check-update [--json]` prints the current and latest version (the up-to-date message includes both). Exit code is 0 for both up-to-date and update-available; 1 only when the check itself fails.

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
