# Bexe

Rust terminal launcher and monitor for Basalt on Linux and Windows. See
[README.md](README.md) for commands, controls, configuration and examples.

## Project boundaries

- Before changing integrations, read Basalt's `AGENTS.md` and `CONTRIBUTING.md`. Check
  local implementation, docs and tests. Consult `../run.sh` when available.
- Invoke Basalt directly. Leave Basalt, its configurations and the original launcher
  untouched unless explicitly authorized.
- Keep development and tests independent of Basalt, Rex, Orca and NVIDIA GPUs. Prefer
  portable Rust APIs. Avoid shell dependencies and hard-coded local paths.

## Hardware and telemetry policy

**Basalt is the sole source of hardware data and runtime telemetry.**

- Before startup only, portable OS APIs may provide generic OS, architecture and memory
  information. Label declared configuration settings separately.
- Never discover inference devices, poll sensors or estimate missing values. Never use
  NVML, CUDA, vendor SDKs, `nvidia-smi` or equivalent utilities.
- Render reported devices without vendor, model or count assumptions. Missing data stays
  unavailable during loading, errors and partial responses. Never substitute zero or local
  measurements. Apply this to history, comparisons and remote sessions too.

## Architecture

One Rust 2024 crate. Check dependency portability and the MSRV in `Cargo.toml`. Use
existing worker threads and blocking Reqwest clients for background HTTP.

- `cli`, `config`, `app`, `editor`, `validate` handle arguments, discovery, picker state,
  external editing and validation.
- `launcher`, `platform`, `logs` supervise processes, isolate OS behavior and continuously
  drain both streams into bounded scrollback.
- `telemetry`, `models`, `status` handle snapshots, model controls and lifecycle rules.
  Keep telemetry independent of local process ownership.
- `tui::session` coordinates dashboard events. Keep rendering free of HTTP and process
  operations. Supervision and polling must continue while scrolling.
- `integration::terminal::summary` resolves session activity. `integration::terminal`
  emits titles and reports for TUI and plain launches.

## Agent workflow

- Prefer targeted searches and diffs. Avoid unrelated refactoring.
- When delegation is requested, prefer lightweight subagents for independent tasks. Give
  each a clear scope and request concise findings.
- Add regression tests for confirmed bugs. Update `CHANGELOG.md` under `## Unreleased` in
  the same change or commit for every user-visible change.
- Update README, the relevant guides in `docs/` and the roadmap in the same
  change as the features or fixes they describe.
- Keep README concise. Put detailed usage, configuration, technical behavior
  and examples in the appropriate guide under `docs/`.
- Verify relative links when adding, moving or renaming documentation.
- Commit or push only when explicitly requested.

## Behavioral invariants

### Configuration and validation

- Discover `basalt_config*.json` in the Basalt root. Exclude totals anywhere in the name.
  Sort the default first, then by case-insensitive stem. Accept UTF-8 BOM and line
  comments outside strings. Keep malformed files visible and editable.
- Suspend and restore the TUI around editing. Rediscover even without saving, preserving
  selection and filter. Validate edited files asynchronously via
  `basalt config check <config> --json` using configured executable and Python.
- Never validate on picker open. Match verdicts by path and revision. Ignore stale
  results. Pending and invalid block launch. Unavailable permits launch only after
  successful local parsing. Cancellation leaves no running child process.

### Process supervision

- Run `basalt serve --config <config>` from the Basalt root. Add `--api-key-file .api-key`
  only for a nonempty first line and no forwarded `--api-key` or `--api-key-file`.
  Preserve forwarded arguments and boundaries.
- Use the effective listener (CLI, configuration, defaults) and authentication for
  telemetry and controls. Never inject raw secrets into arguments or expose them in logs,
  diagnostics, terminal records or commits.
- First Ctrl+C requests shutdown, second forces it. Reap children, stop workers and
  restore the terminal on every exit. Preserve direct-launch exit codes and noninteractive
  plain output.

### Dashboard and model controls

- Distinguish HTTP availability from model readiness. Keep logs accessible through startup
  503s, lazy loading, timeouts, auth failures and outages.
- Preserve tab state, fixed headers, equal wide splits and compact narrow layouts. Respect
  `NO_COLOR`, Basalt severity markers and wrapped-row log positions.
- Separate live rates from previous requests. Keep one Home matrix through unload. Use
  actual map length, neutral unknown placement and reported KV capacity. Never infer
  residency from hit rates. Label illustrative activity separately from MoE routing.
  Animate independently of polling and stop at idle. Preserve `--ascii` and
  `--no-animations`.
- Poll `/health`, `/metrics` and `/v1/models`. Select by server ID locally. Use live
  counter fallback only for the current model. Distinguish RAM parking via `parked_mib`.
  Name the model explicitly in every control request.
- Serialize commands on a separate worker with a dedicated load timeout. Block during
  initialization, loading or pending commands. Disallow sleep and unload with active or
  queued requests. Never retry automatically or wait for in-flight HTTP on shutdown. Leave
  allocation, defaults and configs alone.

### Update check

- Default-on, minimal and non-identifying: background checks cache positive and negative results for 24 hours on a best-effort basis, strict `Location` parsing, silent failures, display only and never auto-install. The cache applies to background checks only; manual checks bypass and refresh it.
- Background caching is best-effort: the automatic check still runs when cache storage is unavailable or unsafe, but does not read or write through a rejected directory/entry (the final app cache directory must be a real directory; symlinked, reparse-point, non-regular or oversized entries are rejected for reads and replacement, while ancestor components honor the configured user cache path). A failed write may cause another background request on a later launch; concurrent launches or interrupted checks may also issue another request. There is no lock or reservation, no filesystem capability probing, and cache reads remain bounded with exclusive temp writes, atomic replacement, cleanup of failed temps and stale-temp pruning.
- Zero startup latency: spawn after the first frame, gated on stdin+stdout `is_terminal()` in one place, with every filesystem and network operation inside a detached-on-`Drop` worker (`sync_channel(1)` + `try_send`). Never spawn on `bexe list`, non-TTY picker fallback or plain `bexe run`.
- Disable wins across `update_check = "off"`, `BEXE_NO_UPDATE_CHECK=1` and `--no-update-check` (respecting the `--` forwarding boundary). `bexe check-update [--json]` is config-free, bypasses the cache read, refreshes it and exits 0 for up-to-date and update-available alike.
- The update client alone honors the system proxy and bundled webpki DER roots; `Monitor`, `Controller` and test clients keep `.no_proxy()` plus an empty TLS root store and must build their clients inside worker threads.
- Never surface update-check errors on `stdout`, OSC 2 or OSC 7501, and never send secrets, cookies or Basalt identifiers.

### Terminal integration

- Use the current terminal only. Require stdout TTY, supported `TERM_PROGRAM` (Rex or
  Orca) and enabled reporting. Never manipulate tabs or windows.
- Preserve OSC 2 titles and OSC 7501 with `state`, `app=basalt`, Base64 UTF-8 `msg`. Strip
  controls, bound lengths and deduplicate output.
- Summarize the full snapshot before Home filtering. Deduplicate adapters and replicas by
  base. Omit ambiguous names, counts and rates. Limit speed-only updates to 1 Hz. Preserve
  status on unknown activity or unauthorized telemetry.
- For one unambiguous load, truncate reported progress to whole percentages using health,
  metrics, then current logs. Clear it on phase change or ambiguity.
- Report `working` during validation, startup, transitions and active or queued work. Use
  `idle` for picker, confirmed inactivity or exits 130/143, `done` for exit 0 and `error`
  for failures. Ignore late samples after exit, retain results until picker return and
  reset caches per session.

## Verification

Run the [release CI](.github/workflows/release.yml) checks and inspect the diff.

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
git diff --check
```

- Cover discovery, editing, validation, cancellation, paths and CLI overrides. Simulate
  children, terminal hosts and HTTP responses. Exercise partial data, multiple devices and
  models, outages, shutdown, narrow TUI and plain output.
- Where available, verify the real Basalt validator with temporary configs and exercise
  supported terminals. Report simulated, live and skipped checks.

## Release checklist

1. Ensure no temporary or untracked handovers remain. Review README, `docs/` and roadmap.
2. Bump `Cargo.toml`, refresh `Cargo.lock` and pin `BEXE_VERSION=vX.Y.Z` in `docs/installation.md`.
3. Move Unreleased entries to one `## vX.Y.Z` section. Keep a fresh Unreleased heading.
   Open with 1–2 short sentences matching previous releases.
4. After bumping, regenerate `assets/bexe-preview.gif` with `python3 demo/record.py` per
   [demo/README.md](demo/README.md). Optionally run `vhs validate demo/preview.tape`
   first. Check GIF readability and privacy.
5. Run verification. Commit all release files together, including the GIF, changelog,
   README and guide updates. Use `Release Bexe X.Y.Z` with the same summary in the body.
   Tag `vX.Y.Z`. Pushing the tag triggers release CI.

## Roadmap

1. **Implemented** — Launcher, editing, validation, dashboard, model controls and
   multi-model terminal reports.
2. **Configuration management** — Favorites, groups, advanced search, creation,
   duplication, comparison and saved preferences.
3. **Monitoring** — More time series, concurrent request details, session history and
   configuration comparisons.
