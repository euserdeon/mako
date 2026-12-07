# Contributing to Mako

Thank you for your interest in contributing to **Mako**! Mako is an ultra-lightweight native Windows desktop shell written in Rust, focused on smooth 120 Hz interaction, minimal memory footprint, and strict safety boundaries.

By participating in this project, you agree to abide by our [Code of Conduct](CODE_OF_CONDUCT.md).

## Development Prerequisites

- **OS:** Windows 10 or Windows 11 (`x86_64`) for running binaries and Windows tests. Linux (`x86_64`) can build and test all platform-agnostic crates via `platform-linux`.
- **Toolchain:** Rust **1.85+** (Rust Edition 2024) with the `x86_64-pc-windows-msvc` target, `clippy`, and `rustfmt`.
- **Build Tools (Windows):** Visual Studio Build Tools with the *Desktop development with C++* workload (MSVC linker + Windows SDK).
- **Optional:** `ffmpeg` on `PATH` if testing video backdrop playback in the standalone `tidal-glass` demo app.

## Project Philosophy & Architectural Rules

Before writing code, please keep these core principles in mind:

1. **Stay lightweight:** No Electron, WebView, Chromium, or heavy GPU runtime stacks. Every new dependency should pull its weight in binary size, compile time, and memory footprint.
2. **Preserve the `#![forbid(unsafe_code)]` boundary:**
   - All pure crates (`tidal-glass`, `shell-core`, `shell-ipc`, `shell-ports`, `shell-ui`, `shell-render`, `finder-core`, `finder-ui`, `finder-render`, `platform-linux`, `shell-bin`, `finder-bin`) **must** keep `#![forbid(unsafe_code)]`.
   - All Win32 / COM / DirectComposition / DXGI FFI must stay isolated in `shell/platform-windows` or `tools/shell-recovery`.
   - Every `unsafe` block must include a concise `// SAFETY:` comment explaining why its invariants hold, and OS resources must be wrapped in RAII guards.
3. **Preserve platform-agnostic core boundaries:**
   - Core, UI, and renderer crates communicate with OS services strictly through traits in `shell/shell-ports`.
   - Changes to `shell-ports` must keep `shell/platform-linux` compiling cleanly so the Linux CI boundary job stays green.
4. **Never leave the user without a taskbar:**
   - Any change touching taskbar hiding, work area (`SPI_SETWORKAREA` / `SHAppBarMessage`), or process lifecycle must preserve the `Ctrl+Alt+Shift+F11` emergency exit and `shell-recovery.exe` watchdog behavior.

For a deeper overview of the workspace, read [docs/architecture.md](docs/architecture.md).

## Local Verification Workflow

Run these checks before opening a Pull Request:

```powershell
# 1. Lint everything with warnings treated as errors
cargo clippy --workspace --all-targets -- -D warnings

# 2. Run all unit tests
cargo test --workspace

# 3. Format changed Rust files (CI checks modified .rs files with rustfmt)
cargo fmt -- --check
# Or check specific files you modified:
rustfmt --edition 2024 --check path/to/changed_file.rs

# 4. Build the release executables when touching binary/platform code
cargo build --release -p shell-bin -p finder-bin -p shell-recovery
```

If you modified rendering, window chrome, menus, taskbar behavior, or Finder OLE drag-and-drop, also run the relevant checks in [docs/manual-tests.md](docs/manual-tests.md) and include notes or screenshots in your PR description.

## Branch & Commit Conventions

- Branch from `main` using a descriptive prefix (`feat/...`, `fix/...`, `refactor/...`, `perf/...`, `docs/...`, `chore/...`).
- Use [Conventional Commits](https://www.conventionalcommits.org/) for commit messages, scoped to the affected area when helpful:
  - `feat(finder): add column width persistence`
  - `fix(dock): avoid duplicate hover timer ticks on wake`
  - `perf(tidal-glass): reduce tile classification overhead`
  - `docs(architecture): document Dock <-> Finder named pipe protocol`
  - `chore(ci): update rust-cache action`

## Pull Request Process

1. Keep PRs focused on a single concern so they are easy to review and test.
2. Fill out the Pull Request template completely (summary, verification steps, checklist).
3. Ensure all CI checks (`fmt`, `unsafe-boundary`, `windows`, `linux-boundary`, and `security` when dependencies change) pass before requesting review.
4. Update relevant documentation (`README.md`, `docs/`, `CHANGELOG.md`) when adding flags, config fields, or user-visible behavior.

## Licensing

Mako is licensed under the **GNU General Public License v3.0 (`GPL-3.0-only`)**. All contributions are submitted under the same license, and any new crate dependencies must use a GPL-3.0-compatible license (enforced via [deny.toml](deny.toml)).
