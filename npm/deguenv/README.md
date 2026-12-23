# deguenv

**DeguEnv** (*Universal Development Environment Manager — One tool. Every runtime. Always up to date.*) is a fast Rust application for discovering, diagnosing, and safely updating local runtimes, 14 AI coding CLIs, C/C++ toolchains, and global developer packages through an interactive terminal UI (TUI) and a scriptable JSON CLI.

This package installs the prebuilt `deguenv` binary for your machine. No Rust toolchain needed.

```bash
npx deguenv --demo            # preview the interactive TUI safely
npm install --global deguenv  # install the deguenv command globally
deguenv --check               # scan installed tools and check updates
deguenv --doctor              # verify project .deguenv.json constraints
deguenv --self-update --yes   # update deguenv itself
```

| Platform | Package |
| --- | --- |
| Windows x64 (also ARM64 through emulation) | `@cmm_cmm/deguenv-win32-x64` |
| Linux x64 / ARM64 (glibc) | `@cmm_cmm/deguenv-linux-x64`, `@cmm_cmm/deguenv-linux-arm64` |

DeguEnv supports Windows and Linux (glibc). Linux with musl (Alpine) has no prebuilt binary: build it with Rust (`cargo install --locked --git https://github.com/cmm-cmm/DeguEnv`).

npm installs only the package for your platform. Installing with `--omit=optional` skips it; reinstall without that flag. Set `DEGUENV_BINARY` to run another `deguenv` binary through this command.

Website: <https://deguenv.konexforge.com/>. Documentation and source: <https://github.com/cmm-cmm/DeguEnv>. MIT License.
