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
  - `control/` answers `mako-ctl` (`shell/ctl-bin`); what it can be asked is in
    `shell/shell-ipc/src/control.rs`.
- `shell/desktop-ui`: that desktop's grid, stacks, selection, menus and drawing, with no window
  or system call.
- `crates/`: shared crates (`tidal-glass`, Finder, chrome).

## Hard constraints

- Do not regress `dwm_capture`.
- The Dock and menus stay `WDA_NONE`.
- No DWM injection and no injecting into other apps.
- **0% GPU at idle**: animations must settle and stop requesting frames.
- **One menu, Mako's**: every list of commands (a right click, a button's menu, a submenu) goes
  through `show_glass_menu` with `GlassMenuEntry`; in Sonari, `menus::Builder`. Never draw another,
  not even one that looks alike: it lacks the Dock's glass, and the user sees it. What a row lacks
  (an icon, a value) is added to that menu.
- **One glass, the Dock's**: a panel that hangs over a window (a popover, a list, an alert, a
  tooltip) is on the Dock's glass too, never on Windows' blur with a painted fill, shadow and edge.
  In Sonari that is `sonari/glass_layer.rs`: draw only what lies on the panel and give it the rect.
- Tests must not be intrusive: no real windows or focus stealing in unit tests.
- Never run `cargo fmt --all`. Format only the files you touched, if at all.
- Never commit secrets.
- **No text in code**: everything Mako shows comes from `shell-core/src/i18n/`, one file per
  language (`en_us.rs` is the default, `pt_br.rs`). Add the field to the struct in `mod.rs` and
  to every language; a missing one does not compile, and `no_loose_text` fails on text written
  elsewhere. A new language is a new file, a `Language` variant and its `native_name`.

## Controlling the running Mako

The user's Mako may run as an administrator (*Settings → General → Run Mako as administrator*).
Windows then keeps your session from closing it, sending it messages or clicks, and reading its
threads. That is by design: do not look for a way around it. Use `mako-ctl.exe`, next to the
`mako-shell.exe` that runs (`mako-ctl help` lists it all):

```powershell
.\dist\mako-ctl.exe status
```

| Command | What it does |
| --- | --- |
| `status` | Version, process, path, uptime, each Dock (hidden, covered, full-screen window, moving), what is open, the last frame telemetry. `exe_replaced`: the file on disk is not the one that runs. `silent_ms`: how long the Dock's thread has said nothing; quiet is normal at rest. |
| `threads` | Processor time of each thread, by name. |
| `trace 10` | Logs every frame for 10 s (60 at most) to `%APPDATA%\MakoShell\glass_trace.log`. |
| `mission`, `launcher`, `switcher`, `settings` `open` / `close` | What a click or a shortcut opens. `--display N` picks the display: 0 is the main one, then from left to right. |
| `window activate` / `minimize` / `restore <hwnd>` | A window the Dock lists, by its handle. |
| `dock show` / `hide` / `auto` | Holds the Dock for a minute at most. |
| `quit`, `restart` | Closes cleanly and waits for the end; `restart` waits for the next one, from the same path. |

The answer is JSON on stdout. Exit codes: 0 done, 1 refused or failed (`why` says which), 2 not a
command, 3 Mako is not running or the switch is off.

- It works only with *Settings → General → Let tools control Mako* on. **Only the user turns it
  on**, and answers the question an administrator's Mako then asks. On exit code 3, tell them; never
  write the setting, the config or the registry yourself.
- Being able to is not being told to: quit or restart the user's Mako, or open things on their
  screen, only when what they asked for needs it. `status`, `threads` and `trace` disturb nobody.
- `restart` does not carry administrator rights over, so with that switch on Windows asks the user
  (UAC). If nobody is there to answer, use `restart --without-admin`: this once it runs as a normal
  program, and says so in `status` (`elevated`).
- A new command goes in the closed list only if a user can already do it with a click, and takes no
  path, command line or free text. `control/tests.rs` has to refuse what is not on it.

## Checks

**Run only what your change needs.** When a change is done, this and nothing else:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/check.ps1
```

It finds what changed since it last passed in your worktree, tests the crates that changed (and
`platform-windows` when it uses them) and runs Clippy. The few slow tests run only when what they
are about changed (`scripts/slow-tests.txt`). It builds at low priority and waits for the check of
another worktree to end, so do not run `cargo` beside it.

- While still at it, run the one test you are working on: `cargo test -p <crate> --lib <name>`.
- `cargo test --workspace`, or the script's `-All`, is for whoever joins the changes: once, before a
  push. Never after each change, and never again for work that another session already checked.
- It changed nothing that runs (documents, the site)? There is nothing to check.
- A new test that takes more than 2 seconds: make it quicker, or add it to `scripts/slow-tests.txt`.

To render Settings snapshots and review both themes, set the output directory and run the
ignored snapshot test:

```powershell
$env:MAKO_SETTINGS_SNAPSHOT_DIR = "$env:TEMP\mako-snap"; cargo test -p platform-windows settings_snapshot -- --ignored
```
