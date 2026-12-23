# Security Policy

## Supported Versions

Mako is currently in active pre-1.0 development. Security fixes are applied directly to the `main` branch and included in the next tagged release.

| Version / Branch | Supported |
| --- | --- |
| `main` | Yes |
| Latest `v*` release | Yes |
| Older releases | No |

## Reporting a Vulnerability

Because Mako interacts with Windows desktop APIs (Win32 hooks, taskbar management, named-pipe IPC, OLE drag-and-drop, and filesystem operations), please **do not report security vulnerabilities through public GitHub issues**.

Instead, report vulnerabilities privately using **GitHub Security Advisories**:

- https://github.com/euserdeon/mako/security/advisories/new

Please include as much of the following as possible:

- Affected component (`mako-shell.exe`, `mako-finder.exe`, `shell-recovery.exe`, `shell-ipc`, `platform-windows`, or `tidal-glass`)
- Exact Windows version/build and Mako version or commit SHA
- Step-by-step reproduction instructions or a minimal proof of concept
- Expected security impact (e.g., privilege escalation, cross-user IPC spoofing, memory corruption in FFI, arbitrary command execution, or denial of service)

### Response Expectations

- **Acknowledgement:** Within 3–5 business days.
- **Triage & Assessment:** We will validate the report, assess severity, and coordinate a fix timeline with you.
- **Disclosure:** Once a fix is ready and released, we will publish a security advisory and credit the reporter (unless you prefer to remain anonymous).

## Security Architecture Notes

- **Memory safety boundary:** All 12 pure/non-FFI crates enforce `#![forbid(unsafe_code)]`, verified on every PR in CI. Only `shell/platform-windows` and `tools/shell-recovery` contain `unsafe` FFI code.
- **Dependency & license hygiene:** Automated `cargo-audit` (RustSec) and `cargo-deny` checks run weekly and on every `Cargo.toml` / `Cargo.lock` change.
- **Local IPC scope:** Mako's programs talk over per-user local Windows named pipes (`\\.\pipe\mako-<program>-<user>`) with newline-delimited JSON messages. The rights of each let in the same user only, never from the network or from a sandbox, and the token of each client is checked as `mako-ctl`'s is. A client has two seconds to say one message of 64 KB at most, and a malformed one is dropped. Settings and the desktop hear only programs in Mako's own folder; the Finder, the Calendar, Notes, the Activity Monitor and Mako Space hear any program of the user's, as they have the user's rights and nothing more to give.
- **The Dock's pipe:** `\\.\pipe\mako-dock-<user>` is always there, and Settings, the Calendar and the desktop change the Dock's settings through it. Its rights let in the same user only, never from the network or from a sandbox; a program that is not in Mako's own folder is let go before a word of it is read; and the token of each client is checked as `mako-ctl`'s is. A client has two seconds to say one message of 64 KB at most, and one that is malformed, or names a device or a pipe as a wallpaper, is dropped. The folder check keeps other programs out, but it is not a boundary against malware already running as the user, which can write to that folder and to `dock.json`: what matters most still needs the user's own yes (Windows' prompt to run as administrator, Mako's own dialog to let tools control an elevated one).
- **Control by tools (`mako-ctl`), off by default:** `\\.\pipe\mako-control-<user>-<session>` exists only while *Settings → General → Let tools control Mako* is on. It takes a closed list of commands (state, quit, restart, and what a click on the Dock does) and no path, command line, library or free text. Its rights let in the same user only, never from the network or from a sandbox, and the token of each client is checked for the same user, the same Windows session and at least the usual (medium) integrity. A Mako that runs as administrator also asks the user in a dialog of its own, which programs without those rights cannot click, and keeps the answer where only an administrator writes. A restart never carries administrator rights over: Windows asks for them again.
- **No elevated privileges required:** Mako runs as a standard unelevated user process, unless the user turns on *Settings → General → Run Mako as administrator*, which Windows confirms at each start.
- **Portable binaries & SmartScreen:** Pre-1.0 builds are currently unsigned and built from source (or portable static-CRT `.exe` binaries). Once automated releases are introduced, verify downloaded archives against their published SHA-256 checksums.
