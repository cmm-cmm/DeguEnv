# Security Policy

## Supported Versions

| Version | Supported |
| --- | --- |
| `0.1.x` | :white_check_mark: |

## Security Architecture

DeguEnv is designed with defense-in-depth for managing local runtimes and CLI tools:

- **No shell command injection**: All commands are executed via explicit executable + argument arrays (`std::process::Command`), never via shell string concatenation.
- **Secret redaction**: Tokens, passwords, `Bearer` headers, URL credentials, `npm_*` tokens, and sensitive environment variables are automatically redacted from logs, reports, diagnostics, JSON output, and TUI panes.
- **Verified downloads & atomic runtime swaps**: Portable PHP downloads enforce HTTPS without redirects, SHA-256 verification, ZIP path-traversal/reserved-name guards, isolated staging validation, and automatic rollback on activation failure.
- **Self-update**: DeguEnv asks the npm registry or GitHub Releases for its newest version when the TUI starts (at most every 6 hours; `checkSelfUpdate: false` turns it off) and sends nothing but a `deguenv/<version>` user agent. It never updates without confirmation or `--yes`. Downloads use HTTPS only, redirects included, must match the SHA-256 in the release's `SHA256SUMS`, and only the DeguEnv binary is taken out of the archive. The checksum proves the download is intact; it comes from the same GitHub Release, so it does not protect against a compromised release.
- **Cross-process resource locking & durable transaction journals**: Concurrent runs coordinate via OS file locks and crash-recoverable transaction journals.

## Reporting a Vulnerability

If you discover a security vulnerability in DeguEnv, please **do not** open a public GitHub issue.

Instead, please report it privately using **GitHub Security Advisories** ("Report a vulnerability" in the repository's **Security** tab) or via [KonexForge](https://konexforge.com/).

Please include:
- A clear description of the vulnerability and potential impact
- Steps to reproduce or a proof-of-concept
- Affected version and platform (OS / architecture)

We will acknowledge receipt within 72 hours and work with you to coordinate a fix and disclosure.
