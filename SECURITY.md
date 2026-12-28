# Security Policy

Bexe is the local launcher and monitor for Basalt. This policy covers the `bexe` crate, the install scripts (`install.sh`, `install.ps1`) and the published release assets. Vulnerabilities in the Basalt engine, server or validator belong to [jesdga95/basalt](https://github.com/jesdga95/basalt).

## Reporting a vulnerability

Do not open a public issue, discussion or pull request for a vulnerability.

Report it privately through GitHub's [private vulnerability reporting](https://github.com/PierpaoloPernici/bexe/security/advisories/new) (Security tab). Include:

- Bexe version (release tag or `bexe --version`) and commit when building from source
- OS and architecture (Linux x86_64, Linux ARM64 or Windows x86_64) and terminal host when relevant (Rex, Orca or plain terminal)
- Affected behavior and a minimal reproduction using temporary, redacted configurations
- Observed impact and any suggested fix

Never include a real API key, the contents of `.api-key`, personal paths, usernames, hostnames or complete Basalt configurations. Redact them before sending; a minimal configuration with temporary paths is enough. The report is private. Repository maintainers can invite additional collaborators to the advisory.

## Supported versions

Security fixes land on `master` and ship in the latest release; older releases receive no backports. Support is best effort, with no response deadline or bounty. Please allow time for a fix before public disclosure. Credit is given unless you prefer otherwise.

## Scope

In scope:

- **Secrets**: an API key read from `api_key_file` or forwarded with `--api-key` appearing in logs, dashboard output, OSC 2 titles, OSC 7501 reports, error messages or arguments the user did not supply. Bexe passes only the key file path with `--api-key-file` unless the user forwards authentication arguments, and reads the key only for authenticated HTTP requests.
- **Untrusted Basalt data**: model names, log lines, health responses and metrics reaching terminal control sequences, HTTP headers or file paths outside the documented behavior. Bexe strips control characters and bounds OSC output.
- **Configuration handling**: path traversal, glob patterns, editor and validator invocation, and argument handling for discovered configuration files. Bexe runs programs directly without a shell and passes each path as a separate argument.
- **Updates and releases**: `install.sh`, `install.ps1`, checksum verification, release assets, GitHub Actions workflows and the in-binary release update check. `SHA256SUMS.txt` is published in the same release and detects corrupted or tampered downloads, not a compromised release. The background startup update check makes minimal, non-identifying HTTPS requests to the GitHub latest-release redirect and caches positive and negative results for 24 hours on a best-effort basis; concurrent launches or interrupted checks may issue another background request. This caching applies to background checks only and manual `bexe check-update` bypasses it; a failed cache write or unusable/unsafe cache storage is simply not used, so later launches may issue additional background requests. The check parses the redirect strictly (host, path prefix, single segment, semver), never follows redirects, never downloads or executes anything, and never sends cookies, identifiers or Basalt API keys. It is display-only and can be disabled with `update_check = "off"`, `BEXE_NO_UPDATE_CHECK=1`, `--no-update-check` or a `--no-default-features` build. The bundled TLS stack (rustls with the ring provider and a bundled root store) is maintained on a best-effort basis like the rest of the dependency tree.
- **Local API use**: dashboard telemetry and model controls bypassing configured authentication or sending the API key anywhere other than the configured listener. The update check is the only outbound endpoint the shipped binary contacts and never carries the API key, cookies or any identifier.

Out of scope:

- Local inputs trusted by design: `bexe.toml`, `basalt_exe`, `python`, `EDITOR`/`VISUAL`, `BEXE_INSTALL_DIR` and the terminal environment are controlled by the user; anyone able to change them can already run code.
- Putting an API key in Basalt JSON configurations or command-line arguments, which is [explicitly discouraged](docs/configuration.md#authentication-and-security).
- Running Basalt without authentication on a reachable listener; see the [installation guide](docs/installation.md#optional-authentication).
- Vulnerabilities in Basalt itself, third-party terminal emulators or upstream dependencies without a Bexe-specific impact.

Bexe displays Basalt logs and includes them in plain output; review them before sharing. See [Authentication and security](docs/configuration.md#authentication-and-security) for key handling.
