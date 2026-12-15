# Changelog

All notable changes to **DeguEnv** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - 2026-12-15

### Added
- Initial release of **DeguEnv — Universal Development Environment Manager** (*One tool. Every runtime. Always up to date.*).
- Interactive terminal UI (TUI) powered by Ratatui with dark/light/monochrome themes, Vietnamese & English localization, mouse support, Unicode icons, animated progress indicators, and responsive layouts.
- Fast local discovery with indexed `PATH` lookup, direct filesystem inspection for global `npm` and `cargo` installations, direct HTTP npm registry metadata queries with CLI fallback, and parallel inventory/probe execution.
- Multi-ecosystem support: Built-in CLIs (`claude`, `codex`, `copilot`, `agy`, `herdr`, `git`, `lazygit`), WinGet, Scoop, Chocolatey, `npm`, `pnpm` (including `pnpm self-update`), `pipx`, `uv`, `.NET global tools`, `Cargo`, `Homebrew`, Windows portable `PHP`, and `customTools`.
- Interactive TUI workflows: sorting (`O`), extended status filters (`V`), group switching (`g`), plan preview with per-item toggle (`P`), resume (`B`), retry failed (`T`), live diagnostics (`Y`), interactive history drill-down (`H`), live worker scaling (`+/-`), repair (`E`), rollback (`X`), PHP Runtime & Journal tabs with in-TUI recovery (`R`), and full Settings (`S`).
- Durable transaction journal, cross-process resource locks, automatic log retention pruning, buffered session logging, secret redaction, and Windows Task Scheduler + desktop notifications.
