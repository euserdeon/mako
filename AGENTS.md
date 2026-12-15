# AGENTS.md

Guidance for AI agents working on **Mako**, a Rust desktop shell for Windows 11. It provides a
macOS-style Dock, menu bar, Finder and Settings, with Liquid Glass surfaces.

## Skills: read before working

| Skill | Use it when |
| --- | --- |
| [`complete-system`](.agents/skills/complete-system/SKILL.md) | **Always**, for any change to a screen, pane, control, window, menu, Dock behaviour, setting or animation. Inventory the system and implement *everything* it implies: navigation and Back/Forward, every control state, keyboard, pointer, persistence, live apply, light and dark, DPI, motion, idle cost and tests. Walk its checklist again before reporting. |
| [`tidal-glass-liquid-ui`](.agents/skills/tidal-glass-liquid-ui/SKILL.md) | Designing or changing any Liquid Glass surface, lens, liquid knob or morph animation. |

A change is not done until the `complete-system` checklist has been walked. Report any item
left out or not verified; never drop it silently.

## Layout

- `shell/shell-core`: platform-agnostic domain logic (appearance, dock model, theme).
  - No OS, windowing or GPU dependencies.
- `shell/shell-render`: Dock rendering.
- `shell/shell-bin`: the `mako-shell` executable (Dock app, IPC, appbar).
- `shell/platform-windows`: Win32 hosts.
  - `settings/` is the Settings app, split into `layout.rs` (geometry, hit list), `scene.rs`
    (drawing) and `mod.rs` (state, input, physics).
  - `win_anim/` is the window animations.
  - `desktop/` is the Windows side of `mako-desktop.exe`, the desktop in place of Explorer's.
- `shell/desktop-ui`: that desktop's grid, stacks, selection, menus and drawing, with no window
  or system call.
- `crates/`: shared crates (`tidal-glass`, Finder, chrome).

## Hard constraints

- Do not regress `dwm_capture`.
- The Dock and menus stay `WDA_NONE`.
- No DWM injection and no injecting into other apps.
- **0% GPU at idle**: animations must settle and stop requesting frames.
- Tests must not be intrusive: no real windows or focus stealing in unit tests.
- Never run `cargo fmt --all`. Format only the files you touched, if at all.
- Never commit secrets.
- **No text in code**: everything Mako shows comes from `shell-core/src/i18n/`, one file per
  language (`en_us.rs` is the default, `pt_br.rs`). Add the field to the struct in `mod.rs` and
  to every language; a missing one does not compile, and `no_loose_text` fails on text written
  elsewhere. A new language is a new file, a `Language` variant and its `native_name`.

## Checks

```powershell
cargo test -p platform-windows --lib settings
```

```powershell
cargo clippy --workspace --all-targets
```

To render Settings snapshots and review both themes, set the output directory and run the
ignored snapshot test:

```powershell
$env:MAKO_SETTINGS_SNAPSHOT_DIR = "$env:TEMP\mako-snap"; cargo test -p platform-windows settings_snapshot -- --ignored
```
