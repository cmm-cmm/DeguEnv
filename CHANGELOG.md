# Changelog

All notable changes to **DeguEnv** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.4.3] - 2026-12-26

### Fixed
- Updating through npm, pnpm or Bun in the first minutes after a release could remove DeguEnv: npm's servers list the new `deguenv` before the package with its executable, and the package manager then installs it without one. DeguEnv now waits until both are listed (up to 6 minutes, `Ctrl+C` stops it) before it changes anything. If the installed version still does not run, the previous one is installed again.
- After a pnpm update DeguEnv could find the old executable and miss that the new version did not run.

### Changed
- The release workflow publishes `deguenv` to npm only after its platform packages have been visible for 5 minutes, so earlier versions and plain `npm install -g deguenv` are covered too.

## [0.4.2] - 2026-12-26

### Fixed
- Updating DeguEnv itself on Windows failed with "Không giải phóng được file" / "Could not release" when another program, such as an antivirus scanner, had its executable open for a moment. DeguEnv now waits up to 15 seconds for the file, and starts npm, pnpm, Bun or Yarn again when they hit the same lock. If the file stays locked, the message names it and says what to do, and the installed version keeps working.
- On Windows the update prepares the new file completely before it moves the installed one, and a step that fails halfway puts the old one back even when that takes several tries.

## [0.4.1] - 2026-12-26

### Added
- **PHP without a `php.ini` can be updated**: the update creates one from the package's `php.ini-development`, with `extension_dir`, the extensions Composer and common frameworks need, and a CA file.
- **CA file for cURL**: when cURL is loaded and `php.ini` names no CA file, or names one inside the PHP folder that is gone, HTTPS calls fail. An update now downloads Mozilla's bundle from curl.se, checks its SHA-256 and sets `curl.cainfo`. A bundle added this way is refreshed with later PHP updates; an empty `curl.cainfo =` line opts out.
- **Repair of an incomplete PHP**: a runtime on the newest version that lacks `php.ini`, a CA file or an extension DLL is listed as an update that says what it will add. Files that earlier versions left behind come back from the backup of that update.

### Changed
- `php.ini` is kept byte for byte. Lines are only added, never rewritten; before, extension lines became absolute paths and line endings changed.

### Fixed
- Updating PHP dropped everything in its folder that `php.ini` did not load as an extension: the CA file, `composer.phar`, other extension DLLs, session and log folders. All of it now moves to the new version.
- PHP updates were refused when `php.ini` was not UTF-8, enabled an extension whose DLL was missing, loaded one twice or used a deprecated setting, or when Xdebug could not reach its client.
- A failed or cancelled PHP update no longer leaves its staging folder on the disk.

## [0.4.0] - 2026-12-23

### Added
- **DeguEnv updates itself**: the About tab (`F6`) shows the installed and the newest version, how this copy was installed, and updates it after confirmation (`U`; `R` checks again). A newer version also marks the About tab with `↑` and appears in the Tools status line. npm, pnpm, Bun, Yarn and Cargo copies update through their own manager; a binary from GitHub Releases is downloaded, checked against `SHA256SUMS`, tried, and swapped in, with the old one restored if the new one does not run. npx, project, Volta, mise and source copies show the command to run. Updates are recorded in History.
- `--self-update` for scripts (plan by default, `--yes` to run, `--dry-run`, `--json`).
- Setting **Check for new DeguEnv** (`checkSelfUpdate`, on by default): the start-up check asks npm or GitHub at most every 6 hours.

## [0.3.1] - 2026-12-21

### Added
- **Docker tab search, filter & detail scrolling (`F5`)**: press `/` to search containers live (with bracketed paste & `Esc` clearing), `V` to cycle status filters (`All / Updates / Running / Attention`), and `[` / `]` or mouse wheel over the Details pane to scroll long update plans.
- **Direct `.NET` global tools filesystem discovery**: reads `~/.dotnet/tools/.store/` directly instead of spawning the .NET CLR (`dotnet tool list -g`) on every scan, with automatic fallback.
- **Cross-process Docker container locks**: prevents concurrent DeguEnv sessions from updating the same container simultaneously.
- **English localization in Docker TUI**: translates Docker daemon, registry, and blocker messages cleanly when English UI is selected.

### Changed
- **Faster scans (~48% faster cached `--check`, ~33% faster `--refresh`)**: parallelized non-WinGet runtimes (`rust`, `bun`, `deno`, `composer`, `flutter`) into Phase 1 alongside package-manager inventories and added a 120s short-TTL cache for `winget list` (invalidated automatically after any WinGet update).
- **Zero idle mouse-move redraws**: TUI now ignores `MouseEventKind::Moved` events instead of redrawing the entire frame on cursor hover.
- **Modularized Docker implementation**: extracted `src/docker/update.rs` and `src/docker/demo.rs`, and added `timeout_recv_response` (12s) + per-page cancellation checks + per-repository tag deduplication + 64-item `docker inspect` batching.
- **Website showcase**: added an interactive `Docker (F5)` mode to the homepage workbench and a Docker Container Updater Bento card.

### Fixed
- Fixed `--docker-update --yes --json` emitting plain-text progress lines to `stdout` before JSON output, and fixed `--demo --docker-update ... --plan` returning empty steps.
- Fixed Docker confirmation modal mouse handling so clicking navigation tabs (`F1–F6`) cannot escape the confirmation dialog or leave it stuck behind another tab.
- Fixed MSYS2 `gcc` showing `CHECK+UPD` when already up to date (`CURRENT`), and cached `pacman -Si` lookups for MSYS2 `gcc`, `clang`, and `cmake`.
- Fixed WinGet inventory skipping machines that only had WinGet-managed runtimes (e.g. Node.js, PowerShell, Docker) without `git`/`gh`.
- Hardened standalone Docker container recreation to check for existing `<name>-deguenv-backup` before `docker stop`, inspect the pulled reference consistently, fall back to `docker compose ps -q` when verifying Compose updates, and avoid empty-list `Checking` flicker.

## [0.3.0] - 2026-12-19

### Added
- **Docker tab (`F5`, or `C` from Tools)**: lists containers, checks each image's registry for a newer image behind the same tag (Docker Hub, GHCR, Quay, MCR, loopback and private registries; anonymous Registry v2 lookups with a `docker buildx imagetools` fallback that uses `docker login` credentials), hints at newer tags with the same shape, and updates containers after confirmation. Compose services use `docker compose pull` + `up -d --no-deps`; standalone containers are recreated from `docker inspect` with automatic rollback to the old container if the new one fails to start, exits or turns unhealthy. Updates are recorded in History and the session logs.
- `--docker` and `--docker-update <NAME|all>` (plan by default, `--yes` to run, `--dry-run`, `--json`) for scripts.
- Label `deguenv.update=false` to keep a container out of updates.

### Changed
- About moved from `F5` to `F6`; Docker takes `F5`.
- The top tab bar now picks the richest style that fits, so no tab is cut off at 80 columns, and the Tools hint bar drops whole hints instead of truncating the last one.
- HTTPS checks trust the operating system's certificate store, so company proxies with TLS inspection and private registries with their own root certificate work.

### Fixed
- Java was reported as `127.0.0.1` when `JAVA_TOOL_OPTIONS` was set, because the JVM's "Picked up …" line was read as the version.
- `--check` text output keeps its columns aligned when a version is longer than 14 characters (for example `13.3.0-6ubuntu2`).

## [0.2.2] - 2026-12-16

### Fixed
- Aligned the five TUI tabs with their F1–F5 shortcuts and updated the English and Vietnamese guides.
- Added a Save, Discard, or Stay prompt when leaving Settings with unsaved changes by keyboard or mouse, including when quitting the app.

### Changed
- CI builds with Rust 1.89.0 to verify the minimum supported compiler version.
- The release workflow installs the generated npm tarballs and verifies `deguenv --version` on Windows x64, Linux x64, and Linux ARM64 before publication.

## [0.2.1] - 2026-12-15

### Added
- **npm & npx Distribution**: Published the `deguenv` launcher package along with platform-specific binary packages (`@cmm_cmm/deguenv-win32-x64`, `@cmm_cmm/deguenv-linux-x64`, `@cmm_cmm/deguenv-linux-arm64`) supporting `npm install -g deguenv` and `npx deguenv --demo`.
- **Linux ARM64 (`aarch64-unknown-linux-gnu`) Releases**: Added cross-compiled Linux ARM64 release archives (`deguenv-vX.Y.Z-linux-aarch64.tar.gz`) built on Ubuntu 22.04 (`glibc >= 2.35`).
- **Automated npm Trusted Publishing (OIDC)**: Merging a version bump into `main` now automatically builds Windows x64, Linux x64, and Linux ARM64 binaries, publishes the GitHub Release, and publishes all 4 npm packages with provenance via GitHub Actions OIDC.

## [0.2.0] - 2026-12-15

### Added
- **Official Website & Automated Release Pipeline**: Published [deguenv.konexforge.com](https://deguenv.konexforge.com/) (English & Vietnamese, SEO & GEO ready, deployed automatically via Cloudflare Workers Builds) and automated GitHub Actions CI + cross-platform Windows/Linux GitHub Releases with `SHA256SUMS`.
- **Expanded AI CLI & Local LLM Support**: First-class version tracking and native/package-manager updates for `Claude Code` (live GCS/npm version check + `claude update`), `Codex CLI` (`codex update` + npm version check), `GitHub Copilot` (`copilot update` without `CI` interference + npm version check), `Antigravity CLI` (Windows & Linux manifests + `agy update`), `Gemini CLI`, `Qwen Code`, `OpenCode`, `Herdr`, `Cline CLI`, `Amp CLI`, `Goose`, `Aider`, `Kiro CLI`, and `Ollama`.
- **Core Runtime & Environment Adapters**: Native discovery and update integration for `Rust`, `Node.js` (`OpenJS.NodeJS` & `OpenJS.NodeJS.LTS`, Volta, fnm, Scoop, Choco), `Python` (`pymanager`, uv, pyenv, WinGet, Scoop, Choco), `Go` (`go.dev/dl/?mode=json`, WinGet, Scoop, Choco), `C/C++` (`GCC` via MSYS2 `pacman`/WinLibs/Scoop/Choco, `Clang/LLVM`, `CMake`), `Java JDK` (Temurin/OpenJDK), `.NET SDK`, `PowerShell 7+`, `Docker CLI`, `Bun`, `Deno`, `Composer`, `Flutter SDK`, `Ruby`, `Zig`, and `GitHub CLI` (`gh`).
- **5 Curated TUI Themes & Quick Switcher**: Expanded from 2 to 5 themes (`Obsidian`, `Light`, `Midnight`, `Forest`, `Warm Dark`) with live color swatch preview in Settings and instant `Ctrl+T` theme cycling.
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
- Fixed progress tracking appearing stuck at `100%` during post-download installation/verification by detecting sub-stages (`Downloading` -> `Verifying file` -> `Installing` -> `Verify`), capping active progress at `99%`, and rendering animated indeterminate progress bars with live elapsed timers.
- Hardened Windows `npm` global updates and preserved manual-update compatibility: direct `node.exe <npm-cli.js>` invocation (eliminating `cmd.exe` wrapper issues), isolated working directory, `--no-audit --no-fund --no-update-notifier`, automatic `.<pkg>-*` staging cleanup before/after failures & retries, `ETARGET` retry with `--prefer-online`, `EEXIST` fallback with `--force`, blocking Admin UAC elevation on user-profile `npm` directories so manual `npm` runs never hit Admin ACL errors, and direct filesystem version verification.

## [0.1.0] - 2026-12-15

### Added
- Initial release of **DeguEnv — Universal Development Environment Manager** (*One tool. Every runtime. Always up to date.*).
- Interactive terminal UI (TUI) powered by Ratatui with dark/light/monochrome themes, Vietnamese & English localization, mouse support, Unicode icons, animated progress indicators, and responsive layouts.
- Fast local discovery with indexed `PATH` lookup, direct filesystem inspection for global `npm` and `cargo` installations, direct HTTP npm registry metadata queries with CLI fallback, and parallel inventory/probe execution.
- Multi-ecosystem support: Built-in CLIs (`claude`, `codex`, `copilot`, `agy`, `herdr`, `git`, `lazygit`), WinGet, Scoop, Chocolatey, `npm`, `pnpm` (including `pnpm self-update`), `pipx`, `uv`, `.NET global tools`, `Cargo`, `Homebrew`, Windows portable `PHP`, and `customTools`.
- Interactive TUI workflows: sorting (`O`), extended status filters (`V`), group switching (`g`), plan preview with per-item toggle (`P`), resume (`B`), retry failed (`T`), live diagnostics (`Y`), interactive history drill-down (`H`), live worker scaling (`+/-`), repair (`E`), rollback (`X`), PHP Runtime & Journal tabs with in-TUI recovery (`R`), and full Settings (`S`).
- Durable transaction journal, cross-process resource locks, automatic log retention pruning, buffered session logging, secret redaction, and Windows Task Scheduler + desktop notifications.
