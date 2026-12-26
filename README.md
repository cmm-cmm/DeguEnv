<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/DeguEnv_Brand_Kit/banner/github-readme-banner-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="assets/DeguEnv_Brand_Kit/banner/github-readme-banner-light.png" />
    <img alt="DeguEnv — Universal Development Environment Manager" src="assets/DeguEnv_Brand_Kit/banner/github-readme-banner-dark.png" width="100%" />
  </picture>
</p>

<h1 align="center">DeguEnv</h1>

<p align="center">
  <strong>Universal Development Environment Manager</strong><br />
  <em>One tool. Every runtime. Always up to date.</em>
</p>

<p align="center">
  <a href="https://deguenv.konexforge.com/"><img src="https://img.shields.io/badge/Website-deguenv.konexforge.com-00B4E6.svg" alt="Website" /></a>
  <a href="https://www.npmjs.com/package/deguenv"><img src="https://img.shields.io/npm/v/deguenv?color=CB3837&logo=npm" alt="npm version" /></a>
  <a href="https://github.com/cmm-cmm/DeguEnv/releases/latest"><img src="https://img.shields.io/github/v/release/cmm-cmm/DeguEnv?color=22C55E" alt="Latest Release" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-00B4E6.svg" alt="License: MIT" /></a>
  <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-1.89%2B-FF8A3D.svg" alt="Rust 1.89+" /></a>
  <img src="https://img.shields.io/badge/Platform-Windows%20%7C%20Linux-0B1F3B.svg" alt="Platforms" />
</p>

A fast, Windows-first Rust application for discovering, diagnosing, and updating local runtimes and command-line developer tools. DeguEnv ships with an **intuitive interactive terminal UI (TUI)**, a **scriptable CLI mode** for automation, and **redacted JSON output**.

DeguEnv is built by [KonexForge](https://konexforge.com/).

---

## Highlights

- **Fast local discovery & instant startup**: Instant snapshot load (`last-scan.json`) while background scans stream progressive results, single-pass `PATH` indexing for O(1) executable lookups, direct filesystem discovery for global `npm` packages (`node_modules`) and Cargo binaries (`.crates2.json`), direct HTTP npm registry metadata queries (with automatic CLI fallback for authenticated or proxied scopes), and parallel inventory + version probing.
- **Core runtime & environment management**: Built-in adapters for **Rust (`rustup`)**, **Node.js (WinGet `OpenJS.NodeJS`/`LTS`, `volta`, `fnm`, `nvm`, Scoop, Chocolatey)**, **Python (`pymanager`, `uv`, `pyenv`, WinGet, Scoop, Chocolatey)**, **Go**, **C/C++ (`GCC` via MSYS2/WinLibs/Scoop/Choco, `Clang/LLVM`, `CMake`)**, **Java JDK (Temurin/OpenJDK)**, **.NET SDK**, **PHP Portable (Windows)**, **Composer** (`self-update` + pin/rollback), **Bun**, **Deno** (pin/rollback), **Flutter SDK**, **Ruby**, **Zig**, **PowerShell 7+**, **Docker CLI**, and **GitHub CLI (`gh`)**, plus `.deguenv.json` project runtime verification (`--doctor`).
- **Visual, responsive TUI**: Bilingual interface (English & Vietnamese), **5 curated themes** (`Obsidian`, `Light`, `Midnight`, `Forest`, `Warm Dark`) with quick-cycling (`Ctrl+T`) plus Monochrome (`--color never`), compact 1-cell monospace indicators, persistent UI preferences, animated live scan and sub-stage progress tracking (`Downloading -> Verifying -> Installing -> Verify`), KPI metric cards, interactive plan preview with per-item toggles (`P`), `MAJOR` safety confirmation modal on Update All (`A`), inline per-tool policy editing in Tool Details, save-selection-as-group (`Shift+G`), live `PATH`/permission diagnostics (`Y`), interactive session history drill-down (`H`), and live worker scaling (`+/-`).
- **Safe & recoverable updates**: Cross-process resource locking, durable transaction journals, distinct `UpdateFailed` status for accurate retry (`T`), automatic secret redaction (tokens, passwords, URL credentials, `npm_*` tokens), version pinning & rollback (`npm`, `pnpm`, `Cargo`, `.NET`, `Deno`, `PHP portable`, `customTools`), and guided/automated failure repair (`--fix`).
- **Docker container updates**: The `F5` Docker tab lists every container, asks each image's registry whether the tag now points to a newer image (anonymous Registry v2 lookups with a `docker buildx imagetools` fallback for private registries), hints at newer tags with the same shape (`16.2-alpine` → `17.1-alpine`), and updates on your confirmation. Compose services run `docker compose pull` + `up -d --no-deps`; standalone containers are recreated with the same ports, volumes, networks, environment, limits and restart policy, and the old container is put back automatically if the new one fails to start or becomes unhealthy.
- **Updates itself**: the About tab (`F6`) shows whether a newer DeguEnv exists and updates it on your confirmation, through the package manager that installed it or, for a downloaded binary, with a SHA-256 check and automatic rollback. `deguenv --self-update` does the same from scripts.
- **Windows-first polish**: Embedded Windows executable icon & product metadata (`deguenv.ico`), Windows Task Scheduler integration, desktop notifications, and atomic Windows Portable PHP runtime upgrades with SHA-256 verification and automatic rollback.

---

## Installation & Quick Start

### npm / npx (Recommended)

Install the prebuilt native binary via npm (no Rust toolchain required):

```bash
# Install globally
npm install -g deguenv

# Or run directly without installing
npx deguenv --demo
```

npm automatically installs only the matching platform package (`@cmm_cmm/deguenv-win32-x64`, `@cmm_cmm/deguenv-linux-x64`, or `@cmm_cmm/deguenv-linux-arm64`).

### Prebuilt Binaries (Windows x64 & Linux x64 / ARM64)

Download the latest standalone archive with `SHA256SUMS` from [GitHub Releases](https://github.com/cmm-cmm/DeguEnv/releases/latest):

- **Windows x64**: `deguenv-vX.Y.Z-windows-x86_64.zip`
- **Linux x64**: `deguenv-vX.Y.Z-linux-x86_64.tar.gz`
- **Linux ARM64**: `deguenv-vX.Y.Z-linux-aarch64.tar.gz`

### Build from Source / Cargo

Requires **Rust 1.89+**. On Windows (MSVC target), Visual Studio Build Tools with the C++ workload and Windows SDK are required to compile from source.

```powershell
# Build release binary
cargo build --release --locked

# Launch interactive TUI in isolated demo mode (no changes to your system)
.\target\release\deguenv.exe --demo --color always

# Scan installed tools and check available updates
.\target\release\deguenv.exe --check

# Or install globally into Cargo's bin directory
cargo install --path . --locked
```

> `deguenv.exe` is a standalone Rust binary with no Node.js runtime dependency. Package manager adapters (`npm`, `pnpm`, `uv`, `cargo`, `dotnet`, etc.) invoke their respective executables found in `PATH`.

### Updating DeguEnv

DeguEnv looks for a newer version of itself when the TUI starts (at most once every 6 hours). When there is one, the About tab shows `↑` and the Tools status line names the version. Open About (`F6`), press `U`, read the steps and confirm. `R` checks again at any time.

```bash
deguenv --self-update         # show the newest version and the steps
deguenv --self-update --json
deguenv --self-update --yes   # update
```

| Installed with | What the update does |
| --- | --- |
| npm, pnpm, Bun, Yarn (global) | Runs that manager's global install for the new version. npm targets the prefix this copy runs from, so the right Node.js version gets it |
| GitHub Releases archive | Downloads the archive for your platform, compares its SHA-256 with `SHA256SUMS`, tries the new binary, then swaps it in. The old one is restored if the new one does not run |
| `cargo install` | Rebuilds the release tag with Cargo (a few minutes) |
| `npx`, a project dependency, Volta, mise, a source checkout | Shows the command to run; DeguEnv does not change these copies |

Settings, history and logs stay. The open session keeps running the old version until you quit. If the install folder is not writable, DeguEnv says so before changing anything. DeguEnv 0.3.1 and earlier do not have this feature, so update those once with the command you installed with.

To turn the start-up check off, set **Check for new DeguEnv** to Off in Settings (`"checkSelfUpdate": false`). Checking by hand still works.

---

## Supported Ecosystems

| Source | Tools & Runtimes |
| --- | --- |
| **AI CLIs & Local LLMs** | Claude Code, Codex CLI, GitHub Copilot, Antigravity CLI (`agy`), Gemini CLI, Qwen Code, OpenCode, Herdr, Cline CLI, Amp CLI, Goose, Aider, Kiro CLI, Ollama |
| **Core Runtimes** | Rust (`rustup`), Node.js (WinGet/Volta/fnm/Scoop/Choco), Python (`pymanager`/uv/pyenv/WinGet/Scoop/Choco), Go, C/C++ (GCC/MSYS2, Clang/LLVM, CMake), Java JDK, .NET SDK, Bun, Deno, Composer, Flutter SDK, Ruby, Zig |
| **Shell / DevOps / VCS** | Git, Lazygit, GitHub CLI (`gh`), PowerShell 7+ (`pwsh`), Docker CLI |
| **npm & pnpm** | Global packages, including `npm` and `pnpm self-update` |
| **pipx & uv** | Installed Python CLI applications (`pipx`, `uv tool`) |
| **.NET, Cargo & Homebrew** | `.NET` global tools, `Cargo` binaries, `Homebrew` formulae and casks |
| **Portable PHP (Windows)** | Pinned Windows portable runtime with patch/revision updates, backup, and rollback |
| **Custom Tools** | User-defined executables and safe argument arrays for check, update, pin, and rollback |
| **Docker containers** | Containers from Docker Hub, GHCR, Quay, MCR, local and private registries; Compose services and standalone containers |

---

## Interactive TUI

Run `deguenv` in any interactive terminal:

- **Navigation** — `F1` Tools, `F2` Jobs, `F3` History, `F4` Settings, `F5` Docker, `F6` About. Each tab is also clickable. From the Tools screen, `W`, `H`, `S`, and `C` also open Jobs, History, Settings, and Docker.
- **Browse, Search & Filter**:
  - `↑/↓` or `J/K` to navigate, `Space` to toggle selection, `Ctrl+A` to select all eligible tools in the active filter.
  - `/` to search (supports `←/→`, `Ctrl+U`, `Ctrl+W`), `V` to cycle status filters (`All / Updates / Running / Attention / Selected`), `O` to sort (`Group / Status / Name A–Z / Source / Priority`), `g` to switch configured groups (including `"Runtimes"`, `"AI CLI"`, `"Git tools"`, `"npm"`), `Shift+G` to save checked tools as a new group, `Z` to toggle the full supported catalog.
- **Updates & Maintenance**:
  - `U` updates the focused tool, `N` updates selected tools, `A` updates all eligible tools in the active group (with a safety confirmation modal whenever a `MAJOR` upgrade is included), `P` opens an interactive execution plan where you can toggle individual items on/off before running.
  - `B` resumes unfinished jobs from the latest run, `T` retries failed/cancelled jobs, `E` reviews automated repairs, `X` reviews rollbacks, `Y` runs live diagnostics (`PATH` shadowing, versions, directory write permissions).
  - `I` / `Enter` opens Tool Details (Overview with inline policy keys `M` same-major, `L` update level, `N` ignore latest, `+/-` priority; Commands; Environment; Journal with `R` recovery for interrupted transactions; and `PHP Runtime` for portable PHP).
  - In Jobs, `Enter` jumps to the active tool's log, `Space` pauses or resumes, `+/-` scales live workers from `1` to `16`, and `C` stops the run.
  - In History, `Enter` inspects per-tool results in a session. When leaving Settings with unsaved changes, choose `S` to save and continue, `D` to discard and continue, or `Esc` to stay. In About, `U` updates DeguEnv itself (asks first) and `R` checks for a new version. `D` opens the live log viewer from Tools, `?` shows keyboard shortcuts, and `Q` quits.

---

## CLI & Automation

```powershell
# Scan installed tools and versions
deguenv --check
deguenv --check --json
deguenv --check --refresh --all-supported

# Preview update plans and dry runs
deguenv --plan --json
deguenv --update-all --yes --dry-run

# Execute updates headlessly
deguenv --yes --no-tui --workers 6
deguenv --group "AI CLI" --same-major --yes
deguenv --update-all --yes

# Project environment doctor (checks `.deguenv.json` in current or parent directory)
deguenv --doctor
deguenv --doctor --json

# History, diagnostics, repair, rollback, recovery, and redacted reports
deguenv --history --json
deguenv --transactions --json
deguenv --diagnose git
deguenv --rollback npm:pm2
deguenv --fix all
deguenv --recover all
deguenv --check --report report.json

# Check for a newer DeguEnv, then update it
deguenv --self-update
deguenv --self-update --yes
```

Exit codes: `0` success, `1` error or failed check/update, `130` cancelled.

---

## Docker Containers

Open the Docker tab with `F5` (or `C` from the Tools screen). DeguEnv reads containers through the Docker CLI, so it works with Docker Desktop and Docker Engine alike.

| Status | Meaning |
| --- | --- |
| `↑ Update` | The registry has a newer image for the container's tag |
| `↑ Pulled, recreate` | A newer image for the tag is already pulled; the container still runs the old one |
| `✓ Up to date` | The container runs the newest image for its tag |
| `= Pinned digest` | The container uses `image@sha256:…`, which never moves |
| `· Local image` | Built or loaded locally, nothing to compare with |
| `! Check later` | The registry could not be reached or needs `docker login` |

Keys: `U` updates the focused container, `N` the selected ones (`Space`, `Ctrl+A`), `A` every container with an update, `R` checks the registries again and `C` stops a run. Every update asks for confirmation first and shows the exact commands in the details pane.

How an update works:

- **Compose services** — `docker compose -p <project> --project-directory <dir> -f <files> pull <service>`, then `up -d --no-deps <service>`, using the project's own compose files.
- **Standalone containers** — `docker pull`, `docker stop`, `docker rename <name> <name>-deguenv-backup`, `docker create` with the settings read from `docker inspect` (values inherited from the old image are left out so the new image's defaults apply; anonymous volumes are re-attached by name), `docker network connect` for extra networks, `docker start`, then a health check. On any failure the new container is removed and the backup is renamed and started again. The backup is removed only after the new container runs.
- The tag never changes. A newer tag (`1.27` → `1.29`) is shown as a hint for you to change yourself.
- Containers DeguEnv cannot reproduce safely (`--rm`, Swarm or Kubernetes managed, unusual storage or device options, compose files missing on this machine) are marked for a manual update instead. Add the label `deguenv.update=false` to skip a container entirely.

```powershell
deguenv --docker                     # list containers and check registries
deguenv --docker --json
deguenv --docker-update web          # show the plan for one container
deguenv --docker-update all --yes    # update every container with a newer image
```

---

## Configuration & Data

By default, DeguEnv stores data and configuration in `%LOCALAPPDATA%\deguenv` on Windows (`$XDG_DATA_HOME/deguenv` or `~/.local/share/deguenv` on Linux), reading `deguenv.config.json` (with automatic backward-compatible fallback to `update-manager.config.json` and `update-hub.config.json`).

Use [deguenv.config.example.json](deguenv.config.example.json) as a starting point and run `deguenv --help` for all CLI flags.

```json
{
  "workers": 4,
  "updateLevel": "minor",
  "logs": {
    "retentionDays": 14,
    "maxTotalMB": 200
  },
  "policies": {
    "npm:typescript": {
      "level": "patch",
      "range": ">=5.8.0 <5.9.0",
      "priority": 8,
      "ignoredVersions": ["5.8.1"]
    }
  }
}
```

### Project Environment Manifest (`.deguenv.json`)

Place a `.deguenv.json` file at the root of any project to enforce required runtime versions across your team:

```json
{
  "runtimes": {
    "rust": ">=1.89.0",
    "node": ">=20.0.0",
    "python": ">=3.12.0"
  }
}
```

Run `deguenv --doctor` (or `deguenv --doctor --json` in CI) to verify installed runtimes against the manifest. Returns exit code `0` when all requirements pass and `1` if any runtime is missing or out of range.

### Windows Task Scheduler & Notifications

```powershell
deguenv --schedule check --at 09:00 --schedule-preview
deguenv --schedule check --at 09:00
deguenv --schedule update --at 18:00
deguenv --schedule status
deguenv --schedule remove
deguenv --notify-test
```

### Portable PHP on Windows

```powershell
deguenv --configure-php auto
deguenv --configure-php C:\php\php.exe
deguenv --rollback php --yes
```

An update replaces the official files and keeps the rest of the folder: `php.ini` (byte for byte), your extension DLLs, CA file, `composer.phar`, session folders. It also completes what is missing, and the plan says so first: a `php.ini` with common extensions when there is none, and `curl.cainfo` with Mozilla's CA bundle when cURL has no CA file (write an empty `curl.cainfo =` line to opt out). The old runtime stays beside the new one as `.deguenv-php-backup-…` for rollback.

---

## Community, Brand Kit & License

- Brand assets & guidelines: [DeguEnv Brand Kit](assets/DeguEnv_Brand_Kit/brand/brand-guide.md)
- Contributing: [CONTRIBUTING.md](CONTRIBUTING.md)
- Code of Conduct: [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md)
- Security Policy: [SECURITY.md](SECURITY.md)
- Changelog: [CHANGELOG.md](CHANGELOG.md)
- License: [MIT License](LICENSE)
