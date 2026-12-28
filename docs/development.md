[← Back to README](../README.md)

# Development

Bexe is a single Rust 2024 crate targeting Linux and Windows (MSRV 1.88, see [Cargo.toml](../Cargo.toml)). You can build, test and preview configurations without Basalt, Rex, Orca or a GPU.

## Verification

Run the checks matching [.github/workflows/release.yml](../.github/workflows/release.yml):

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
git diff --check
```

Where available, also verify against the real Basalt validator using temporary configurations and test supported terminals (Rex, Orca). Distinguish simulated checks from live checks when reporting results.

## Issues and pull requests

Use the GitHub issue forms for [bug reports](https://github.com/PierpaoloPernici/bexe/issues/new?template=bug_report.yml) and [feature or change requests](https://github.com/PierpaoloPernici/bexe/issues/new?template=feature_request.yml), and fill in [the pull request template](../.github/pull_request_template.md). Include the Bexe platform/version and Basalt version or commit when relevant, and attach screenshots if they help; keep secrets, private configurations, personal paths and identifying details out of text, logs and attachments. Report vulnerabilities privately as described in [SECURITY.md](../SECURITY.md), not in a public issue or pull request.

## Coding agents

Read [AGENTS.md](../AGENTS.md) before changing Bexe. It documents project boundaries, the hardware and telemetry policy, architecture, behavioral invariants, verification requirements and the release checklist.

## Preparing a release

1. Ensure no temporary or untracked handover files remain and review [README.md](../README.md), `docs/` and the roadmap in [AGENTS.md](../AGENTS.md).
2. Bump `version` in [Cargo.toml](../Cargo.toml), refresh `Cargo.lock` and pin `BEXE_VERSION=vX.Y.Z` in [installation.md](installation.md).
3. In [CHANGELOG.md](../CHANGELOG.md), move `## Unreleased` entries into a single `## vX.Y.Z` section, keep a fresh `## Unreleased` heading above it, and open with 1–2 short summary sentences matching previous releases.
4. After bumping, regenerate [assets/bexe-preview.gif](../assets/bexe-preview.gif) on the inference machine with `python3 demo/record.py` (see [demo/README.md](../demo/README.md) for prerequisites; optionally run `vhs validate demo/preview.tape` first). Review the GIF for readability and private information.
5. Run the verification commands above. Commit all release files together with message `Release Bexe X.Y.Z` and the same 1–2 sentence summary in the body, then tag `vX.Y.Z`. Pushing the tag triggers `.github/workflows/release.yml`, and GitHub Releases uses that version's changelog section followed by generated notes.

## Related guides

- [Installation](installation.md) — building from source and release architectures
- [AGENTS.md](../AGENTS.md) — project boundaries, architecture and invariants
- [CHANGELOG.md](../CHANGELOG.md) — release history
