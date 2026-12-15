# Contributing to DeguEnv

Thank you for considering contributing to **DeguEnv — Universal Development Environment Manager**!

## Development Setup

### Prerequisites
- Rust **1.89+** (`rustup update`)
- On Windows (MSVC target): Visual Studio Build Tools with C++ workload and Windows SDK

### Clone & Run
```powershell
git clone https://github.com/cmm-cmm/DeguEnv.git
cd DeguEnv
cargo test
cargo run -- --demo --color always
```

## Quality Checks

Before opening a pull request, please make sure all checks pass locally:

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Guidelines

- **Safety first**: Never execute untrusted text from error output or registry metadata. Keep all subprocess invocations argument-array based (no shell interpolation).
- **Secret redaction**: Any new log, report, or diagnostic output must pass through `process::redact()` / `process::sanitized()`.
- **Cross-platform & Windows-first**: Guard Windows-only behavior cleanly with `cfg!(windows)` and ensure tests pass on both Windows and Linux.
- **TUI ergonomics**: Test responsive layouts at narrow (`44×16`), standard (`80×24`), and wide (`140×42`) terminal sizes, plus light/dark/monochrome modes.
- **Focused PRs**: Keep each PR focused on a single feature, fix, or refactor, and include unit or integration tests where appropriate.

## Submitting a Pull Request

1. Fork the repository and create a feature branch (`git checkout -b feat/your-feature`).
2. Make your changes and add tests.
3. Run `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`.
4. Open a Pull Request describing the motivation, changes, and verification steps.
