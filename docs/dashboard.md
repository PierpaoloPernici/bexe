[← Back to README](../README.md)

# Dashboard and controls

During a supervised session, Bexe displays live status, rates, hardware telemetry, logs and model controls from Basalt without leaving the terminal.

## Tabs

| Tab | Description |
| --- | --- |
| **Home** | [Crystallization](crystallization.md) matrix for loading, weight placement and live inference activity |
| **Logs** | Bounded, colorized server output with scrollback and wrapped-row tracking |
| **Stats** | Recent requests table, token counts, best rates and totals |
| **Hardware** | 60 seconds of per-device load, power and temperature, plus memory, clocks, PCIe traffic, system information and model weights (missing samples leave gaps) |
| **Models** | Every model reported by `/v1/models` (including single-model configurations), with live state, context, requests, adapter grouping and loading errors |

The dashboard reads loading progress and active model status from `/health`, live decode and prefill rates (labeling previous request values when idle) plus active/queued/total requests and per-device GPU and VRAM meters from `/metrics`, and model rows from `/v1/models`.

### Layout and colors

- The top graphs, request summary, GPU panel and tab bar stay fixed across all tabs.
- Tab contents keep a blank row under the tab bar and symmetric one-character side margins.
- **Stats** uses the same 50/50 horizontal split as Decode/Prefill and the GPU panel.
- **Models** uses the same 50/50 split on wide terminals and switches to a compact vertical layout on narrow ones.
- Success confirmations expire, while errors stay visible.
- The header shows a short notice when a newer Bexe release is available (see [configuration](configuration.md#update-check)).
- Bexe respects `NO_COLOR`.

**Telemetry policy:** Bexe reads runtime hardware data only from Basalt. Missing readings stay unavailable.

## Direct launches (`bexe run`)

For `bexe run`, relative configuration paths are searched in the current directory, then `config_dir`, then `basalt_root`. Absolute paths work directly.

- **Interactive (TTY):** when stdin and stdout are terminals, Bexe opens the supervised dashboard directly and exits with Basalt's exit status.
- **Noninteractive (pipe or redirect):** Bexe runs in plain mode, streaming both stdout and stderr directly and propagating the server exit status.
- **Effective API listener:** host and port come from forwarded CLI flags (`--host`, `--port`), then the configuration file, then Basalt's default port (`8080`).

## Keyboard shortcuts

| Key | Action |
| --- | --- |
| `Tab` / `Shift+Tab` | Cycle **Home → Logs → Stats → Hardware → Models → Home**, in either direction |
| `1`–`5` | Select Home, Logs, Stats, Hardware or Models |
| Arrow keys in Hardware | Select the previous or next GPU |
| `M` | Open **Models** directly |
| `L` | Return to **Logs** from Home, Hardware or Models; toggles Logs and Stats elsewhere |
| `↑` / `↓` | Scroll logs, or select a model in Models without contacting the server |
| `PgUp` / `PgDn` | Scroll logs or the selected model's details |
| `Home` | Jump to the oldest retained log line |
| `End` | Resume following live logs |
| `Enter` | Load, wake or restore the selected model in Models |
| `U` / `S` | Unload or sleep the selected model when its state permits |
| `Ctrl+C` | Request shutdown of the whole server (press a second time to force stop) |
| `Enter` / `Esc` / `q` | Return to the picker (or exit after `bexe run`) once stopped |

### Logs indicators

In **Logs**, the scrollbar on the right tracks the visible rows, including wrapped lines. The tab bar shows:

- `↑ TOP` at the oldest retained line
- a percentage while browsing history
- `● LIVE` when following new output
- `↓ END` at the bottom after the server exits

## Model controls

Models are controlled only for the current session; Bexe does not rewrite the configuration or choose a default model for other clients. Every command names the selected server ID explicitly with request body `{"model": "MODEL_ID"}`:

| Action | Basalt endpoint |
| --- | --- |
| Load / restore a parked model | `POST /v1/load` |
| Unload | `POST /v1/unload` |
| Sleep | `POST /sleep` |
| Wake | `POST /wake` |

- **Sleep** and **Unload** are disabled while the selected model has running or queued requests.
- Loading, initialization and pending commands block other model commands, matching Basalt's web console.
- `parked_mib` identifies models parked in RAM.
- Commands run on a background worker with the same authentication as the server; loading has a dedicated 30-minute timeout, while telemetry retains its 750 ms timeout.
- Outcomes are confirmed by subsequent Basalt status responses, not by changing the configuration or assuming a local allocation decision.

## Related guides

- [Crystallization](crystallization.md) — placement matrix, colors, routing and display flags
- [Configuration](configuration.md) — picker shortcuts, editing and validation
- [Terminal integration](terminal-integration.md) — live status in Rex and Orca tabs
