# Changelog

All notable changes to **Mako** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/2.0.0.html).

## [Unreleased]

The first version of Mako, `0.1.0`, is named **MakoOS Carina**.

### Added

- **Minimized windows in the Dock, as on the Mac:** a window you minimize gets a tile of its own at the right of the Dock, showing a miniature of it with its app's icon at the corner; the genie lands on it, a click brings the window back out of it, and its name shows on hover. The Dock opens and closes round the tiles smoothly. *Settings → Desktop & Dock → Minimize windows into application icon* keeps the old way.
- **Activity Monitor (`mako-activity.exe`):** what runs on the computer and what it uses, as macOS' own: CPU, memory, energy, disk and network, with search, details and *Force Quit*. Open it from the Mako menu, Spotlight or the launcher.
  - A program is ended only if it is still the one asked about, as Windows gives a dead one's number to a new one, and one Windows cannot live without is never ended. *Quit* asks a window to close and never ends a program by force on its own.
  - It reads nothing while minimized. What each program sends and receives needs Mako run as administrator.

- **Dynamic Island (off by default):** *Settings → Dynamic Island* puts an island at the top of the display, which grows out of the edge with what is going on and goes again after it.
  - What plays, with its cover, its controls and how far it is; volume, brightness and what the sound comes out of; the timer that runs, alarms and what comes next in the calendar; the last texts copied; a tray for files, texts, links and pictures, dropped on it and dragged out elsewhere; how busy the processor, the memory, the graphics card and the network are; and what other apps notify of, once the user allows that in Windows' privacy settings. Any of them can be turned off.
  - With two things at once the more urgent has the island, and the other is in a drop beside it. What is paused gives the island up a few seconds later. The pointer over it makes it grow a little, a click opens it, one elsewhere closes it, and the wheel turns the volume. Its pages push one another out, each thing on them sliding to its place.
  - Black or the Dock's Liquid Glass, out of the edge with its corners running into it or a pill on its own; its size, corners and bounce, the colour of its moving bars, what is there with nothing going on, and which display it is on are the user's to choose.
  - It is away over an app in full screen, as the menu bar is, and may also be with a window under it, always or never. Files dropped on it arrive with Mako as an administrator too.
  - The words of the song, painted as they are sung, under what plays and, if wanted, in the small island too. They come from lrclib.net, an open collection that gets the name and the artist of what plays: this is off until turned on, in Settings or on the island's music page, and it is the only thing Mako looks for on the internet.
  - While it is on, the floating volume and music panels and the bar's own pills make room for it. In full screen it is gone, but for the volume and the brightness.
  - What a password manager copies is not shown or kept, there or in Spotlight.
- **The look of the menu bar:** *Settings → Menu Bar → Appearance* makes it transparent, frosted or the Dock's own Liquid Glass, attached to the top or floating. Its opacity, blur, color and theme are its own, and its background can always be there. As it comes, it lets more of what is behind through than it did.
- **A menu bar that hides:** always, or with a window below it, besides in full screen. It comes back with the pointer at the top of the display, after as long as *Delay before it comes back* has it, and windows then have the whole display.
- **Launcher in the Dock:** it has an icon of its own after Finder, Mako's eyes over the apps. A click opens it out of the Dock and another sends it back; it can be dragged elsewhere or taken out, and *Settings → Launcher → Show the launcher in the Dock* brings it back.
- **New icons for Finder and the launcher:** Mako's eyes in a magnifier, and over the apps. They stay sharp at any size the Dock has.
- **Icons of your own for apps:** `.icns` files (or `.png`) in `%APPDATA%\MakoShell\icons`, or in `icons` beside `mako-shell.exe`, are shown in the Dock, the launcher and `Alt+Tab` in place of the icons of the apps they are named after. `names.txt` beside them gives an app more names (`code = vscode`). *Settings → Desktop & Dock → Use Mako's icons for the apps it knows* turns them off.
- **Marbles on the left (beta):** *Settings → Desktop & Dock* can give other apps' windows the marbles Finder has, the three round buttons that close, minimize and zoom, on the left. Off by default; any app can be left out, and turning it off puts everything back. Apps that run as administrator keep their own, unless Mako runs as one too. An app that has its buttons on the left already, by a theme or a style of yours, is left alone.
  - In apps with tabs, such as Explorer, the tabs open, close and switch as they do without it, and the bar changes colour together with the window as it comes to the front or goes behind.
  - The only tab of a window drags the window, with its marbles. One of several is the app's to move, and the marbles stay meanwhile.
  - The bar ends where the panels below it begin, also when those start a little way in, as in Antigravity.
  - The marbles and what covers the window's own buttons no longer reach over the content of a maximized window with a standard bar, such as Roblox's.
  - All of the window's own buttons is covered, also where they go on below what is drawn of them, as in the Task Manager when it is not maximized, and in the colours the bar has from one end to the other. That goes on into the round corner and to the edge, but where the edge resizes the window.
  - The buttons an app draws itself are known by how they lie, a dash, something and a cross as far from each other, at any size, strength or distance. Vsync, which draws one smaller when maximized, keeps its marbles then.
  - What is behind the marbles and over the window's own buttons is the app's own bar, live, where that is of one colour: it goes dark and light again together with the app, as when a picture opens over it, at no cost for Mako.
  - What an app has under its bar, as a list that scrolls there, is no longer lit, named or pressed through the bar.
  - An app that has Windows draw the wallpaper behind it, as the Task Manager and others with Mica do, has the same behind its marbles: they match from the first moment, wherever the window goes, in front and behind others.
  - While an edge of a window is dragged, its own buttons stay covered also when the app is slow to draw itself, and the app is not asked anything until that is over, so it resizes as smoothly as without Mako.
  - What covers them meanwhile is inside of the app's window, where Windows moves and cuts it with the window itself, and goes as soon as that rests. An app that does not take it has the marbles' own, as before.
  - The marbles belong to the window they are on, and Windows keeps them over it: the app's own title and buttons no longer show for a moment as another window comes forward, a screenshot is taken or the window is clicked.
  - The colour of the bar is no longer taken from the ground of the app's own buttons, as the Task
    Manager has in front, nor from one that was just lit; what covers them goes around the round
    corner of the window; and what an app says of its buttons as it closes is not kept.
  - Where Windows draws an app's buttons over the app's own bar, as in the Task Manager, they are
    gone instead of covered: nothing of them shows or trails there, in front or behind, and it costs
    nothing. They are back as the marbles are turned off or Mako ends. What is behind the marbles
    there changes with the window as it goes behind others, and leaves its round corner and its
    outline free.
  - The marbles of the app before no longer stay over the next one when Windows is late to tell which is in front, as with one brought back from being minimized.
  - The highlight of what the pointer is on goes away when the window is dragged or what was pressed moves the bar, instead of staying behind in the air.
  - In an app with a menu in its title bar, such as VEGAS Pro, the menus open under their names as those are shown, and the pointer goes from one to the next. Such a menu goes by where the pointer really is, so it is put where the app has the name, and its arrow is drawn where it was. On a display that is scaled the bar goes back where the app has it instead, for as long as a menu is open.
  - An app has its marbles as soon as its window is there, also the first time after Mako starts: how its bar was is kept in `%LOCALAPPDATA%\MakoShell\bars.txt`. What is in the bar no longer goes missing in an app that changes its frame as it opens, as VEGAS Pro does.
  - An app that is busy as it opens is waited for, and one that stops answering for a while keeps its marbles.
  - Maximizing and restoring from the green marble is animated with the marbles on, and shows the app only once it has drawn itself at its new size.
  - The marbles of an app that went behind one that runs as administrator go behind it too, instead of staying over it; and a window that is always on top keeps its marbles when it is maximized.
  - In browsers and other apps built like Chrome, such as Brave, Edge and the apps made with Electron, the buttons that act as they are let go, as the **+** that opens a tab and the cross that closes one, work through the bar: a press reaches the app together with its release, or as soon as it turns into a drag.
  - Over the bar of an app built on Chrome the pointer is the app's own, as without the marbles: it lights its tabs and buttons, animates them and shows their cards, without blinking, and its menus go from one name to the next. So is it in an app made of a page in a web view built on Chrome, as those made with Tauri: what takes the pointer there is a window of Mako's inside of the one that draws the bar, which the app takes for its own. Such an app is no longer asked what is in its bar, which held it still for seconds, most of all the first times.
  - A tab dragged in such an app goes along with the pointer, and the bar and the marbles stay where they are: no tab goes under the marbles. The app gets the pointer as far to the left as its bar is shifted, hidden over it, and the pointer seen is drawn over the tab until it is let go or the tab comes out into a window of its own. The hidden pointer lights nothing it passes over, as the marbles, and is given back the moment the app lets go. The window's own buttons stay covered also when the drag takes the window along, or out into a window of its own as the tab is dragged away.
  - A maximized window built with WinUI 3 comes off the edge when its bar is dragged, and zooms on a double click held a moment: it was asked the way it ignores while the button is down, and stayed where it was. Once off the edge, its own buttons stay covered for the rest of the drag. An app that puts its own windows over what covers its buttons from inside, as such an app does, has them covered from outside from then on: they no longer show for a frame here and there while it is dragged.
- **A window dragged by its bar is never behind the pointer, not by a frame.** Windows shows the pointer the moment the mouse moves, and a window only at its next frame, once its app took it there: dragged by its bar, every window trails the pointer, with Mako or without. Now, while it is dragged, the app's own window is made clear and goes along unseen, and what is seen is drawn by Windows from it into a window of Mako's, which goes to where the pointer is together with the marbles and with a pointer Mako draws, the real one hidden, all in the same frame. Where the button is let go the window is put, seen again, and what stood in for it goes. Should Mako be gone in the middle of a drag, `shell-recovery.exe`, or Mako as it starts again, gives the window back. The marbles stay over it for as long as it is dragged. So it is for browsers and for apps made of a page or with a web view, as WhatsApp. The app's window is asked to follow only once it got to where it was last asked, from a thread of its own: an app slower than the display, asked at each frame, fell further and further behind, stopped drawing after some seconds of a drag and was taken for not answering. Each frame of a drag waits for the display the pointer is on, so a fast drag no longer skips, and what stands in for the window is kept from one drag to the next, so a drag starts at once. When the button is let go the real pointer is back at once, and what stood in for the window stays where it was let go until the app's window is there, a quarter of a second at most, so nothing jumps back. Let go at the end of a quick drag, with the hand still going, the window no longer goes on past where the button went up only to come back to it. The marbles no longer go missing for a frame just after: only those of Mako's windows that are not already on top are put back on top, and what stood in for the window, out of sight and kept for the next drag, is no longer taken for a window the marbles go under.
- **Marbles stay off a window whose bar cannot make room for them**, as Steam's friends list: what is at the start of its bar, a picture of the player, goes on below it, and moved over for the marbles it was torn in two. Such a window keeps its own buttons, and marbles shown from a look before it was all drawn go at the next look. A bar seen so only once, as a page on its way, keeps its marbles, and one whose marbles went is looked at a while longer, so they come back once the page is there.
- **Behind the marbles is the colour of the bar, not of the window's rim**: in Steam a line of another colour runs down the edge of the window, and it was taken for the bar, so the marbles sat on a patch of another colour for good. That rim now stays the app's own beside the marbles, as all down the window, and what moved starts after it, so it is not seen again a little to the right.
- **Over the moved bar of an app made of a page, as Steam, the pointer lights what it is on**: a page that opened put the app's own window back over the one of Mako's inside it that takes the pointer there, and the app, with the pointer where it really is, lit what was the room of the marbles to the right, Exibir for Steam. Mako's goes back over it at the next look, click or change of window in front.
- A window dragged by its bar stays with the pointer and stops where the button is let go. With a mouse that tells where it is a thousand times a second, each of its moves moved the window, which takes the app about ten milliseconds: the window fell further behind with every one, and went on for a moment after the button was let go, out to where the pointer was by then. Moves still to be handled are now taken together, as Windows does, and each is where the pointer was when it went there.
- A bar over a toolbar with a round corner, as a browser's, ends where the toolbar begins: the toolbar's first row is no longer moved along with the bar, which left it a pixel lower under the marbles.
  - What holds up the marbles for more than a quarter of a second is written down in `capture.log`, with what it was.
  - A double click on the bar of a maximized window no longer holds everything up for seconds before it zooms: a window dragged off the edge is asked once to come off and not waited for, and a double click whose first press already had it come off leaves it so.
  - In other apps, such as Firefox, the pointer going over the tabs no longer has their crosses and lights blink: what it is on is lit by Mako, with its name. Finding it looks only at the bar instead of going through all of the window, which in a browser with a long page took seconds.
- **Mako as administrator:** *Settings → General → Run Mako as administrator* (off by default) lets it reach the windows of apps that run as one: their bars, their place and their marbles. Windows asks for consent each time Mako starts. What is opened from the Dock and the launcher still runs as you, not as administrator, and so do Finder, Settings and the desktop. Windows lets no files be dragged to the Dock meanwhile.
- **Launcher (Windows key):**
  - One tap of the Windows key pours a drop of the Dock's own Liquid Glass out of it and opens it, in a single motion, into the launcher; the drop lets go of the Dock as it settles. Another tap, `Esc`, a click outside or a launch makes it flow back.
  - Tabs along its bottom: *Home* (most used apps and recent files with their thumbnails), *Apps* (all of them, by kind), *Files* and *Actions*, a board of live tiles (a timer dial, the wallpaper, screen capture, the appearance, Do Not Disturb, downloads, the Dock, the Trash); *Clipboard* can be added in Settings. Typing searches at once, as in Spotlight.
  - A side column with the clock and the week, what is playing, Wi-Fi, Bluetooth, Focus and the appearance, and, if wanted, what comes next and the volume and brightness.
  - *Settings → Launcher* chooses its size, how blurred its glass is, which tabs and cards it has and in what order, and can leave out the column, the power button or either half of *Home*.
  - Its cards, buttons and filters are Liquid Glass of their own. Its glass is a menu's, a little clearer: light in the light theme and dark in the dark one over any desktop, with the colours behind it showing through, and blurred the more the more there is behind it. With the rest of the display blurred, all of it blurs in one motion, behind the glass of the launcher and the Dock too.
  - Its blur is *Dynamic*: the Dock's own over something calm, and more over a page of text. Switched off, a slider sets it.
  - What is playing is on glass of its cover's colour.
  - Its tabs are named under their icons, the chosen one in a glass lens and in the accent colour. The icons are Mako's own, drawn around a drop: in lines, and filled on the chosen tab.
  - Its power button comes apart into liquid drops, *Sleep*, *Restart* and *Shut Down*, each with its colour and its name, and turns into the cross that has them run back into it; it can be turned back half way. *Restart* and *Shut Down* still ask first. With animations off, in Mako or in Windows, it changes at once.
  - Its tabs slide as one strip, the page that comes pushing out the one that goes, and what is scrolled fades at the ends of its view all the while.
  - It lies behind the Dock and the menu bar, so a magnified Dock is never covered.
  - Opens on the display the pointer is on, over borderless full-screen apps too, bringing a hidden Dock up with it. `Win+…` shortcuts are unchanged.
  - Also in the Dock's right-click menu, with a switch (`launcher_key`) to give the key back to Start.
- **The Dock and `Alt+Tab` are the glass of macOS's Dock**, measured on it: as light, over the dark and over the light, with its corners, its narrow lens and its blur, a line of light above and below and a fine dark one at the sides, and no shadow. *Rim Light*, *Bevel* and *Shadow* set how much of each.
- **Settings → Appearance:** *Blur* really blurs what is behind the Dock (the few taps it had hardly showed), a glass colour shows on dark glass, *Dispersion* past its default is more than a hairline, and a wide *Bevel* no longer leaves a crease at the Dock's ends.
- **One *Blur* for everything:** it reaches the very edge of the glass instead of giving way to a sharp, coloured outline, and the windows of Settings, Finder and Calendar follow it too, as it is changed.
- **Apps that run as administrator** (WizTree, say) come up from the Dock, the launcher, Spotlight, `Alt+Tab` and the menu bar when minimized, and can be minimized and closed. A click that does nothing says why in `capture.log`.
- **Installers are in the Dock:** windows that are a dialog of their own, as those of many installers and uninstallers, are listed in the Dock, `Alt+Tab` and the menu bar like on the Windows taskbar. Dialogs that belong to another window still are not, and an installer that ran from the temporary folder is not kept among the recent apps.
- **Apps left behind for long come forward with their motion:** picked in the launcher or Spotlight too, where a running app is brought forward rather than started again; and the Dock's glass shows them at once when they come forward by themselves.
- **Dock clicks with the launcher open:** the app clicked stays in front; the closing launcher no longer brings the app from before back over it, and the app right behind the launcher is shown, not minimized.
- **Tone for everything:** less of it now clears the glass of the launcher, Control Center, menus, HUD and alerts too, not only the Dock's, and their text turns light or dark with what is behind. It no longer takes the blur away with it.
- **The Dock's glass follows a window dragged under it** while it is dragged, not only once it is let go, and shows what is there when the Dock comes back from hiding.
- **The Dock's glass no longer flashes the app before** for a moment after switching to one that is slow to come up.
- **The Dock's glass keeps up with an app that leaves full screen:** the video no longer stays behind it for a moment after it is gone from the screen.
- **No more glow around icons and text in the launcher:** black icons were taken for letters and lit around, and so was text on glass light enough for it. Only text on glass too dark for it is, now.
- **Menus are panes of glass in light mode:** light over the darkest wallpaper and still of its colours, with the round corners of the lists in Settings and a deeper shadow.
- **Menus in dark mode** have a soft grey light of their own, as macOS 27's: they stand out from what is dark behind them instead of sinking into it, and their shadow is faint instead of a black frame.
- **The edge of the glass** of the launcher, menus and Control Center is a fine glint above and below, of the colour of what is behind, instead of a white outline.
- **No more freeze at the first menu, launcher or `Alt+Tab`** after Mako starts: the glass was compiled anew with each start, some 18 seconds during which whatever opened first stood still. It now comes compiled, and is drawn once out of sight so that the display's driver is ready for it too.
- **Text on glass no longer jumps between light and dark** as a live wallpaper changes behind it, where *Tone* is set low enough for it to follow that: it melts from the one into the other, and the glass with it, in the launcher, Spotlight, Control Center, the menu bar's panels and menus.
- **Every menu blurs as the launcher does:** Spotlight, context menus, the menu bar's panels, HUD and alerts blur what is behind the more the more there is to see there, and follow it as it changes. Finder's menus are of that glass too, no longer the system's plain blur, and the lists inside the windows follow the tone. The corners of the glass have no crease.
- **The player:** it shows the cover of the song that plays, not of the one before, and in Control Center and Now Playing its glass is of the cover's colour as in the launcher.
- **Focus has an icon of its own:** a bell struck through; the moon is only the dark appearance's.
- **Behind the glass:** what is there is looked at once more after switching apps, so the Dock does not go on showing the app before; light text has no dark halo over dark glass.
- **The Dock can float further from its edge:** *Settings → Desktop & Dock → Distance from Edge*, on any side, live; maximized windows, the launcher and the volume HUD keep clear of it.
- **The menu bar has Mako's two eyes** in place of the whole logo.
- **Mako's own logo** on the menu bar, in *About Mako* (with a dark version) and as the icon of `mako-shell.exe`.
- **`mako-shell --config <file>`:** Settings, Finder and Calendar opened from that Dock now use the same file instead of the default one.
- **`Alt+Tab`:** drawn with the Dock's own glass and border, larger icons, the app's name under the panel, and a drop of glass that follows the choice. The pointer picks too, once it moves.
- **Menus, Control Center and Spotlight** are the Dock's glass at any setting.
- **Menu bar:** each display shows the app in front on it, not the one in focus on another, and its text stays readable over the bar's own frost.
- **Genie:** the window fades into the Dock's glass as it opens and out of it as it minimizes, instead of cutting in at the end.
- **Finder:** new line icons in the sidebar, in the accent colour. A folder where many files come at once lists them all.
- **Screen capture:** restarting it (a display change, a lost device) no longer crashes the shell.
- **A macOS-style desktop (`mako-desktop.exe`, *Settings → Desktop*, off by default):**
  - The files of the Desktop folder and the disks on a grid from the top right, with Finder's icons and previews, names in two lines cut in the middle, tags, item info, and the Finder's sizes and colours for what is chosen.
  - Stacks, Sort By, Snap to Grid, Clean Up (By), rename in place, rubber band, arrows and type to select, Quick Look, undo, and drag and drop with any app, over every display at its own scale.
  - The Finder's menus on Mako's glass, with *Open With*, *Compress*, *Make Alias*, tags, *Eject*, and *Show More Options* for Windows' own menu, which runs in a process of its own.
  - Explorer's icons are only hidden while it runs: they come back when it is turned off, on exit and after a crash (`shell-recovery.exe --restore-desktop-icons`), and where they lie is never changed.
- **Onboarding, Shortcuts & Distribution (Phase F):**
  - First-run Liquid Glass Welcome dialog (`show_welcome_dialog`, `DockConfig::onboarding_completed`, `--welcome` CLI flag, Help → *Welcome to Mako…*) with zero interruption to legacy configs and 0% GPU at idle.
  - Updated *Mako Keyboard Shortcuts* guide displaying live Spotlight hotkey, Window Switcher, Window Tiling, Finder Pro, and Emergency Recovery shortcuts.
  - Portable Windows x64 release packaging script (`scripts/package-release.ps1` with `-StaticCrt` and `SHA256SUMS.txt`), Inno Setup installer script (`installer/mako.iss`), and automated GitHub Release workflow (`.github/workflows/release.yml`).
  - Expanded CI `#![forbid(unsafe_code)]` boundary checks to all 17 safe crates and Windows build verification to all 5 core executables.
- **Finder Pro (`mako-finder.exe`, Phase E):**
  - Interactive Breadcrumb Path Bar (`Ctrl+Shift+P`) with ancestor click navigation, middle-click open in new tab, right-click context menu, drag-and-drop onto ancestor segments, and narrow-window truncation.
  - Liquid Glass *Go to Folder…* modal (`Ctrl+Shift+G` / `Ctrl+L`) with `~` / `%ENV%` expansion, async live subdirectory suggestions (`Tab` completion), clipboard paste (`Ctrl+V`), and inline validation.
  - Back/Forward vertical scroll position restoration plus `Ctrl+[` / `Ctrl+]` and keyboard Browser Back/Forward shortcuts.
  - Bounded Undo/Redo file operation history (`Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y`) for Rename, Batch Rename, Move, Create Folder, and Duplicate.
  - Collision-free macOS-style *Duplicate* (`Ctrl+D`), *Copy Path* (`Ctrl+Alt+C`), and multi-item *Batch Rename* sheet (`F2` with *Replace Text*, *Add Text*, and *Format* modes, live Example preview, and collision detection).
  - Collapsible right-hand Preview / Inspector pane (`Ctrl+Shift+I`) across List and Icon views with interactive 7-color macOS Tag swatches, metadata table, 2×2 Quick Actions, and multi-selection summary.
  - Quick Look Pro (`Space`) with zero-dependency Xcode-inspired Light/Dark syntax highlighting + line-number gutter, WinRT multi-page PDF navigation (`←`/`→`), image dimensions footer, and header *Copy Path* action.
  - Custom Pinned Sidebar Favorites (*Add to Sidebar* / *Remove from Sidebar*) persisted in `finder.json`.
- **Complete Settings (`mako-settings.exe`, Phase D):**
  - Live bilingual sidebar search (`Ctrl+F`) jumping directly to pages and focusing matching controls with Back/Forward history.
  - Complete *General* pane: Start at Login (pointing at `mako-shell.exe`), live Replace Taskbar toggle via IPC, JSON glass/settings profile Export & Import, and `shell-recovery.exe` watchdog status badge.
  - Dedicated *Spotlight* pane (live global hotkey switcher + category toggles) and *Wallpaper* pane (live miniature desktop preview, wallpaper picker, screen fit modes via `IDesktopWallpaper`, and dynamic Light/Dark wallpaper pair sync).
- **Spotlight Power-User & Menu Bar Media (Phase C):**
  - Offline unit and currency converter (`30 c to f`, `5 km para mi`, `100 usd em brl`) and open-window switcher inside Spotlight.
  - Event-driven in-memory Clipboard History (`AddClipboardFormatListener` / `WM_CLIPBOARDUPDATE`, 0% idle CPU) searchable via `clip` / fuzzy matching with quick clear action.
  - Interactive Menu Bar *Now Playing* pill (SDF audio bars + SMTC `MediaWatcher` with zero polling), Liquid Glass popover with album art & playback controls, right-click quick Play/Pause, and Settings toggles.
- **Window Management, System Tray & Live Menu Bar (Phases A–B):**
  - Dock Folder Stacks (Fan/Grid/List popovers, sorting, drag-and-drop), Trash live badge & Empty Trash, and Recents section.
  - Floating Liquid Glass System HUD (Volume/Mute/Brightness/Media track changes), Liquid Glass `Alt+Tab` Window Switcher, and global `Ctrl+Alt` Window Tiling with snap preview overlay.
  - Event-driven `Shell_TrayWnd` System Tray proxy with pinned bar icons and Liquid Glass overflow popover.
  - Live Menu Bar Timer/Agenda pill & popover synchronized with `mako-calendar.exe` and Spotlight quick timer/alarm/event creation.
- **Internationalization (`shell-core::i18n`):**
  - Full EN-US and PT-BR localization across Shell, Menu Bar, Spotlight, Settings, Finder, and Calendar enforced by compile-time catalog checks and `no_loose_text`.
- **CI/CD, Security & Docs:**
  - GitHub Actions CI, weekly `cargo-deny` / `cargo-audit` security workflow, Dependabot, issue/PR templates, and full technical documentation (`docs/architecture.md`, `docs/configuration.md`, `docs/troubleshooting.md`, `docs/manual-tests.md`).

### Changed

- **The Dock and the menus have macOS 27's glass, measured on its screenshots:** the edge is a lens again, where what is behind bends round the curve instead of being smeared along it; the Dock has a thin bright line along its top and foot and a fine dark one only at its sides; the menus are as clear and as light as the Mac's, with their rim, their soft shadow and a finer outer line.
- **Control Center, as macOS 27's:** a grid of four columns with its measures, clear pieces of glass that follow what is behind each of them and keep white text legible over a white page, a bright rim along their top and foot, thin sliders without a knob, the SF-style icons (Wi‑Fi, Bluetooth, Nearby Sharing, Cast, Focus, the headphones when a Bluetooth headset is connected), and lists of Wi‑Fi networks, Bluetooth devices and sound outputs. All of it from the keyboard too.
- **Finder:** in columns, the details of the selected file fill the room left beside them and follow the window's size, with a bigger picture where it fits. The preview pane follows it too, and its buttons never climb over the tags in a short window.
- **Desktop:** icons and names glide to their new place and size, also after *Clean Up*, another order, or a drop on the grid.
- **Settings → Desktop & Dock:** the apps with marbles are on a page of their own, opened from one row that says how many are off. The list made the page longer with every app open.
- **Icons:** Finder, the menu bar and its panels, menus, Spotlight, the launcher, Settings and Calendar use [Cupertino Icons](https://pub.dev/packages/cupertino_icons), in the style of Apple's symbols. Control Center keeps its own.

- **Mako takes less of the computer** (#72, #74, #78):
  - The Docks, the menu bars, the panels, the island, `Alt+Tab` and the captures behind their glass share one graphics device, where each had its own of 16 threads and 16 to 48 MB. Only the window animations keep theirs.
  - The desktop takes 93 MB and not 141, until its first menu is opened.
  - The glass lets go of the pictures of a menu or the launcher 5 s after it closed, and Mako of the decoded wallpaper after 30 s.
- **Island:** only the part of it that shows is drawn, and small or silent it rests (#77).

### Fixed

- **The glass costs the GPU much less, and looks the same** (no pixel off by more than 1 of 255): the Dock is drawn only where it has glass, not over all its window; the frosted glass of the Dock, the menu bar, the menus and the launcher no longer works out a slight blur it then covers whole; and the desktop behind the glass is read where Windows puts it, instead of being copied whole for each frame, which a GPU that shares its memory with the processor feels most.
- **The menu bar is no longer drawn for each frame of the black island**: while music plays, its glass took the island for something moving behind it.
- **The glass no longer keeps an old picture when the last change behind it comes at a bad time**: if somebody had the glass's picture at that moment, the change was taken as shown, and the Dock, the menus or the menu bar went on with the one from before until something else moved. Now they look again.
- **The genie and an app coming forward no longer lose frames, nor does the Dock's glass under them**: when the glass was busy they waited for it for up to 15 ms instead of one, and the glass went without that frame. Bringing a window back also stopped for a moment near its end.
- **The Dock and the island are no longer drawn for what moves beside them**: something animated on the desktop next to the Dock, or an app changing under the closed island, had all their glass drawn again for nothing, at about 3.5 % of the GPU with nobody at the computer. What moves behind the glass is still followed frame by frame.
- **The Dock's glass** no longer keeps the app before behind it, nor misses the fade from one to the other, while the pointer rests on it and the menu bar changes: up to some seconds.
- **Menus on the second display** no longer have behind them the windows of the main one, after a menu was open there: their glass was a flat grey of another app.
- **Finder's menus** have what is behind them in their glass again, and not the wallpaper alone.
- **The first menu after Mako is updated** no longer takes more than a second to open: the display's driver makes what the glass is drawn with ahead, for the very device that draws it.
- **Glass that nobody sees is no longer drawn** (#72, #73): once used, `Alt+Tab` and the volume panel went on following what moved behind them, hidden. With a full screen app over all of Mako's glass, what is behind is looked at once a second.
- **The Dock no longer stops for a moment when a tray icon changes** (#80), and reading the sound devices no longer leaks memory.
- **Marbles:** an app with something over its title bar, such as a palette, is not made to draw itself again and again for as long as it is there (#76).
- **Logs** no longer grow without end, and nothing waits for the disk to write one (#81).
- **An app not used for long comes forward without a blank frame.** Its last picture stays until it has drawn itself again, for as long as that takes within about a second.
- **A window restored from the Dock no longer turns blank as its animation ends.** An app that was slow to draw itself could be seen with only its background for a moment.
- **The Dock no longer blinks as a window animation starts.** It could be gone for one frame as a window was minimized, restored or brought forward.
- **Desktop, icon size:** icons that snap to the grid stay in their column and row when their size, the spacing or the text changes, instead of trading places at every step of the slider. One that no longer fits takes the nearest free cell and goes back once there is room.
- **Marbles on apps that were open before Mako** are in the right place and colour as it starts. They could keep those the app's bar had the last time, until the app was clicked.
- **Closing a window with a marble or from the Dock** no longer blinks: it was gone for a moment, with its marbles left behind, before its animation began.
- **A window that closes behind others** goes quietly, where its animation used to come out over them.
- **A click in the Dock always does what it is for:** should the window animations get stuck, the Dock goes on without them, and a window closing can no longer get them stuck.
- **An app with its video floating (Picture-in-Picture):** the Dock and `Alt+Tab` bring its window forward again, where the little one was taken for it.
- **Windows that open under the menu bar,** or above the display, glide down below it. Only the ones let go of there by hand did.
- **Menus of the desktop and Finder:** the first one shows its glass at once. The wallpaper behind it was only read as that menu opened, which took seconds with a large picture: it is read as Mako starts now, from the copy Windows keeps of it.
- **Starting with a large wallpaper:** the picture is decoded once and shared by the glass, the animations and the bar of every display, instead of once for each of them.
- **Spotlight:** apps, folders, files and windows have an icon where there was an empty box.
- **`Alt+Tab` with the mouse:** the highlight is where the pointer is as soon as it is where `Tab` goes. Passing over several apps quickly, it trailed well behind; and where the plain glass stands in for the Dock's, it was drawn at only 20 frames a second while the mouse moved.
- **Desktop and window animations:** the wallpaper no longer jumps a few pixels and the desktop's icons no longer vanish for a moment as an app or Settings opens (#59). The copy of the screen an animation is drawn over now cuts a "Fill" wallpaper where Windows does, and has the desktop's icons and the windows behind in it.

### Licensing

- Licensed workspace under GNU General Public License v3.0 (`GPL-3.0-only`).
