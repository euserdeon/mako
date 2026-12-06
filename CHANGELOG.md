# Changelog

All notable changes to **Mako** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- **CI/CD & Automation:**
  - GitHub Actions CI workflow (`.github/workflows/ci.yml`) running diff-scoped `rustfmt`, `#![forbid(unsafe_code)]` boundary verification, Windows MSVC Clippy/tests/builds, and Linux portability boundary checks.
  - Weekly and dependency-triggered security & license audit workflow (`.github/workflows/security.yml`) using `cargo-deny` and `cargo-audit` with GPL-3.0-compatible license allowlist (`deny.toml`).
  - Dependabot configuration (`.github/dependabot.yml`) for grouped weekly Cargo and GitHub Actions updates.
- **GitHub Templates & Community Docs:**
  - Structured YAML Issue Forms (`bug_report.yml`, `feature_request.yml`, `config.yml`) and Pull Request template.
  - `CONTRIBUTING.md`, `SECURITY.md`, `CODE_OF_CONDUCT.md`, and `rustfmt.toml`.
  - Technical documentation: `docs/architecture.md`, `docs/configuration.md`, and `docs/troubleshooting.md`.
- **Mako Finder (`mako-finder.exe`):**
  - Native Windows file manager with Tidal Glass HostBackdrop sidebar/toolbar, async directory/icon/thumbnail workers (images & PDFs), minimalist file icons, color tags, Miller columns, Quick Look, external OLE drag-and-drop, smooth VSync scrolling, and global theme synchronization with the Dock via `shell-ipc`.
- **Mako Dock (`mako-shell.exe`):**
  - Refracting Liquid Glass Dock with DWM live backdrop / DXGI Desktop Duplication fallback, parabolic spring magnification, Liquid Glass context menus with hover submenus, high-DPI icon extraction, and taskbar replacement.
- **Recovery & Safety (`shell-recovery.exe`):**
  - Standalone recovery utility and zero-CPU kernel-wait (`WaitForSingleObject`) crash failsafe watchdog, plus `Ctrl+Alt+Shift+F11` emergency hotkey.
- **Tidal Glass (`crates/tidal-glass`):**
  - Pure safe-Rust CPU optical glass renderer with Snell meniscus refraction, Gaussian blur, spring physics, Criterion benchmarks, legacy SSE2 stress harness, and standalone interactive demo app.

### Changed

- Updated `README.md` with CI/security/license badges, full workspace layout (including Finder and `shell-ipc`), release build commands, and documentation index.

### Licensing

- Licensed workspace under GNU General Public License v3.0 (`GPL-3.0-only`).
