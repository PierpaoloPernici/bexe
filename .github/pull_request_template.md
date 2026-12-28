<!--
One topic per pull request. State what changed and the evidence for it.
Read AGENTS.md and docs/development.md first; they are the project rules.
Write "n/a" and the reason for a section this change does not touch.

Report vulnerabilities privately at https://github.com/PierpaoloPernici/bexe/security/advisories/new
Keep secrets, private configurations and identifying details out of text, patches and attachments.
-->

## What this changes

<!-- The behavior before and after. Name the affected Bexe area: picker, dashboard/TUI, plain output, CLI, configuration discovery/validation, terminal integration, update check, packaging or docs. -->

## Why

<!-- The bug, the failure or the motivation. Link the issue if there is one. -->

## Change type

- [ ] Feature or behavior change (needs tests and docs)
- [ ] Bug fix (needs regression coverage)
- [ ] Terminal integration or TUI (needs layout, NO_COLOR/--ascii and Rex/Orca checks where relevant)
- [ ] Config, CLI or packaging (needs discovery/validation/CLI tests)
- [ ] Update check or network behavior (needs parser/cache/opt-out and privacy checks)
- [ ] Docs or assets only

## Evidence

Fill the rows the change needs. For the rest write "n/a" and why.

| Check | Result |
| --- | --- |
| Tests / regression | New or changed tests, and whether evidence is simulated, live or skipped |
| CLI and configuration | `bexe list`/`init`, discovery, editing, `basalt config check` with temporary configs when available, or why not applicable |
| TUI and plain output | Picker/dashboard/plain behavior, narrow and wide layouts, `NO_COLOR`, `--ascii`, `--no-animations`, stdout and OSC boundaries |
| Terminal integration | Rex/Orca OSC 2 titles and OSC 7501 reports for the affected states, or why not applicable |
| Platforms | Linux x86_64/ARM64 and/or Windows x86_64 checks, or why not applicable |
| Docs | README, `docs/`, `bexe.example.toml`, `init` template, `AGENTS.md`, `CHANGELOG.md` updated or why not needed |

## Tests run

<!-- The exact commands and results. If a check is missing or skipped, say why and what was tested instead. -->

- `cargo fmt --check`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test --locked`
- `git diff --check`

Include `--no-default-features` checks when feature-gated paths change, and distinguish simulated, live and skipped checks.

## Not in this PR

<!-- Follow-ups split out of this change, to keep it one topic. -->

## Checklist

- [ ] Commits are focused and each one builds; the branch is based on current `master` so the diff shows only this change.
- [ ] Behavior changes update `CHANGELOG.md` under `Unreleased` and the relevant README, guides or roadmap in the same change.
- [ ] Tests cover the changed behavior, including partial data, outages or platform paths where relevant.
- [ ] Terminal/UI changes preserve fixed layout, equal wide splits, compact layouts, `NO_COLOR`, `--ascii` and OSC/stdout boundaries.
- [ ] Hardware and telemetry details still come only from Basalt; missing data stays unavailable and is never guessed.
- [ ] No secrets, API keys, private configurations, personal paths, usernames or hostnames in text, code, logs or attachments.
- [ ] No generated artifacts, raw logs, temporary files or handover files are included.
