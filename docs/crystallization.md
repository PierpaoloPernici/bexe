[← Back to README](../README.md)

# Crystallization

Crystallization is Bexe's persistent **Home** matrix for loading progress, weight placement and live inference activity.

## Matrix lifecycle

Home opens with a faint hexagonal matrix. Six cells around the center form the Basalt mark.

- **Loading:** the matrix grows outward with the reported weight loading progress. A moving front without a percentage means progress is unknown.
- **Ready:** the center lights when Basalt confirms readiness. A new request takes priority over that transition.
- **Idle:** the layout stays still.
- **Unloading:** the structure dissolves. This does not indicate a measured time remaining.
- **Failed:** a failed model briefly flashes red. This does not indicate a measured time remaining.

## Reading the labels

Read the two labels above the matrix independently.

- **Live weight placement** uses the displayed model's `/metrics` map:
  - **Copper:** VRAM
  - **Blue-grey:** peer GPU
  - **Charcoal:** RAM
  - **Yellow:** file storage

  A sample can cover several layer-expert pairs or a range of weight bytes. Smaller windows group adjacent samples and show a tier only when it has a majority. Mixed, unknown and unsampled cells stay neutral. Request hit rates never determine placement.

- **Routing aggregated** uses Basalt's MoE lookup rates. Orange intensity reflects relative activity within a sample window. The pulse is an animation of those rates; individual flashes do not identify token events.

- **Illustrative** marks prefill waves, Dense decode sweeps and fallback motion when routing is missing. These indicate the execution phase; they do not identify an executing layer or a measured expert. Missing placement remains neutral.

## Footer details

When space permits, the footer shows model and memory details:

- **KV usage:** counts tokens held by running requests. Capacity appears only when Basalt reports it.
- **`KV config`:** the declared cache format, independent of weight quantization.
- The matrix follows the displayed model even when overall throughput includes other loaded models.

## CLI display options

All three display options belong **before** the forwarding separator (`--`):

```sh
bexe --no-animations
bexe --crystal-mode compact
bexe run basalt_config.json --ascii --no-animations -- --port 9000
```

| Option | Behavior |
| --- | --- |
| `--crystal-mode <auto\|large\|compact\|glyph>` | Controls the crystal renderer (`auto` selects large 5×6 half-block crystals on spacious terminals, compact 3×4 on medium ones, and single-cell glyphs on narrow ones) |
| `--no-animations` | Keeps measured updates and disables timed effects |
| `--ascii` | Replaces the Home matrix glyphs for fonts without hexagons |

## Colors and animation loop

- Bexe uses terminal color hints for RGB, indexed and basic palettes.
- Set `NO_COLOR=1` for monochrome output.
- Animation frames run independently of HTTP polling and stop when Home is hidden.

## Related guides

- [Dashboard](dashboard.md) — tabs, shortcuts and model controls
- [Configuration](configuration.md) — launcher options and Basalt config files
