# Changelog

All notable changes to **DeguEnv** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- **Core Runtime Adapters**: Native discovery and update integration for `Rust` (`rustup` + `channel-rust-stable.toml`), `Node.js` (`nodejs.org/dist/index.json` + `volta`/`fnm`/`nvm`/WinGet/Scoop/Chocolatey), `Python` (`endoflife.date` + `pymanager`/`uv`/`pyenv`/WinGet/Scoop/Chocolatey), `Go` (`go.dev/dl/?mode=json` + Scoop/Chocolatey/WinGet), `Bun` (`bun upgrade`), `Deno` (`deno upgrade` with pin & rollback), `Composer` (`composer self-update` with pin & rollback), and `GitHub CLI` (`gh`).
- **Project Environment Doctor (`--doctor`)**: Evaluates `.deguenv.json` runtime version constraints (`semver` ranges) from the current or parent directory with text and `--json` output.
- **Instant Snapshot Startup & Streaming Scans**: Loads `last-scan.json` immediately on TUI launch while refreshing in the background with progressive updates.
- **Persistent TUI Preferences**: Remembers sort mode, status filter, active group, and catalog toggle across restarts (`ui-prefs.json`).
- **In-TUI Policy Editing & Custom Groups**: Edit per-tool `sameMajor` (`M`), `level` (`L`), `ignoredVersions` (`N`), and `priority` (`+/-`) directly inside Tool Details, and save checked tools into a named group via `Shift+G`.
- **Safety Guards**: Confirmation modal before executing Update All (`A`) when `MAJOR` bumps are present, and unsaved-changes confirmation on `Esc` in Settings.
- **Windows Binary Icon & Metadata**: Embedded `assets/DeguEnv_Brand_Kit/ico/deguenv.ico` and Windows version/product metadata via `build.rs` (`winresource`).
- **Windows UAC Elevation Fallback**: Automatically detects permission-denied write failures on Windows (such as updating system-installed Composer in `ProgramData`) and prompts for Administrator elevation via the native Windows UAC dialog, capturing elevated output and exit status cleanly.
- **Expanded Test Coverage**: Added unit and integration tests for policy evaluation, `UpdateFailed` retry eligibility, `.deguenv.json` doctor checks, runtime manifest parsers (including `go1.x.y`), fast local `npm`/Cargo discovery, repair & resume planning, snapshot/preferences persistence, and new TUI workflows.

### Changed
- Added dedicated `Status::UpdateFailed` variant (distinct from `Status::CheckFailed`) so failed update runs remain eligible for `T` (Retry failed).
- Added default `"Runtimes"` group (`rust`, `node`, `python`, `go`, `php`, `bun`, `deno`) to default configuration.
- Modularized `src/discovery` (`fast_local.rs`, `runtimes.rs`) and `src/tui/view` (`theme.rs`, `panels.rs`) for improved maintainability.

### Fixed
- Fixed version extraction regex (`model::version`) to recognize Go's `go1.x.y` version format (e.g., `go version go1.24.2 windows/amd64` and `go.dev/dl/?mode=json`).
- Fixed Python detection on Windows when installed via Python Install Manager (`pymanager` / `WindowsApps`) by probing PATH candidates in order instead of blindly skipping `WindowsApps`.
- Hardened Windows `npm` global updates: isolated working directory to prevent local `.npmrc` interference, added `--no-audit --no-fund --no-update-notifier`, automatic cleanup of orphaned `.<pkg>-*` staging directories, retry/backoff on `EBUSY`/`ENOTEMPTY`/`EPERM`, automatic `--force` fallback on `EEXIST` shim conflicts, Node-bundled `npm-cli.js` execution for `npm` self-updates to avoid file locking, and direct filesystem version verification.

## [0.1.0] - 2026-12-15

### Added
- Initial release of **DeguEnv — Universal Development Environment Manager** (*One tool. Every runtime. Always up to date.*).
- Interactive terminal UI (TUI) powered by Ratatui with dark/light/monochrome themes, Vietnamese & English localization, mouse support, Unicode icons, animated progress indicators, and responsive layouts.
- Fast local discovery with indexed `PATH` lookup, direct filesystem inspection for global `npm` and `cargo` installations, direct HTTP npm registry metadata queries with CLI fallback, and parallel inventory/probe execution.
- Multi-ecosystem support: Built-in CLIs (`claude`, `codex`, `copilot`, `agy`, `herdr`, `git`, `lazygit`), WinGet, Scoop, Chocolatey, `npm`, `pnpm` (including `pnpm self-update`), `pipx`, `uv`, `.NET global tools`, `Cargo`, `Homebrew`, Windows portable `PHP`, and `customTools`.
- Interactive TUI workflows: sorting (`O`), extended status filters (`V`), group switching (`g`), plan preview with per-item toggle (`P`), resume (`B`), retry failed (`T`), live diagnostics (`Y`), interactive history drill-down (`H`), live worker scaling (`+/-`), repair (`E`), rollback (`X`), PHP Runtime & Journal tabs with in-TUI recovery (`R`), and full Settings (`S`).
- Durable transaction journal, cross-process resource locks, automatic log retention pruning, buffered session logging, secret redaction, and Windows Task Scheduler + desktop notifications.
