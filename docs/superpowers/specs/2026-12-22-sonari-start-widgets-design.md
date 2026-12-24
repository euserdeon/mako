# Sonari: the Start Page as a desktop of widgets (design)

Asked for on 2026-12-21: customise the Start Page "MUITO, deixar praticamente igual a area de
trabalho, com widgets em LIQUID GLASS PROFUNDO, igual do control center e o usuario poder escolher,
posicionar e mais uma lista gigante doq ele pode fazer". The calls the builder made are marked
*(call)*.

## Intent

The Start Page stops being a fixed column and becomes a canvas. Everything on it is a widget: a
piece of Control Center's glass that is picked from a gallery, put anywhere, sized and dressed.
Whoever changes nothing keeps today's page.

## What is there today

| Part | Behaviour that stays |
| --- | --- |
| Search field | A click hands over to the address field |
| Sonari Now | Memory, processes, processor, frames; measures once a second only while seen |
| Favorites | Icons, folders that open in a popover, drag to reorder, Add Shortcut, context menu, middle click |
| Frequently Visited | Icons, context menu (hide), middle click |
| Reading List | Rows with address, marks as read |
| Recently Closed | Rows, reopen |
| Background | Wallpaper, space picture of the day (with credit), own picture, plain; soft or sharp |
| Corner | Settings gear, Customize menu |

Around it: scrolling, a bar sliding in or out, light and dark, three scales, two languages.

## The glass, and what it costs

The widgets use the shader of the menus and Control Center (`menu_glass.hlsl`) with separate pieces
(`with_tiles`): the thicker bevel, the blur of 3.75 pt, the fine bright line above and below. What is
behind is the Start Page's own background, which Sonari already has in memory. So there is no screen
capture, no extra window and no DWM call. `glass_plate.rs` draws the pieces off screen and gives the
picture back; it is kept until the layout, the look or the background changes.

Measured (release build, 1920x1032, 12 pieces of 376x266, this computer):

| What | Time | When |
| --- | --- | --- |
| Whole page | 9 to 14 ms | Once per change of layout, look or background, on the thread that makes the background |
| One piece, 456x346 with its shadow | 1.0 to 3.1 ms | Each frame while a widget is dragged or resized |
| At rest | nothing | The page is only copied |

A frame has 8.3 ms at 120 Hz, so one moving piece fits. Several selected widgets are carried as one
picture *(call)*, so the cost does not grow with how many there are.

Without a graphics device the page keeps today's frosted panels.

**White is macOS 27's, by the numbers** (`white_is_as_macos_has_it` keeps them):

| | macOS 27, light | Where it was measured |
| --- | --- | --- |
| Solid | 255 all over, to the very edge; a shadow the same all round, 17% in the first two DIPs, 4% in the next two, 2% in the two after | the widget gallery's picture in Apple's Mac User Guide, its widgets shown at about 0.6 of their size |
| Tinted, no colour of its own | black behind it is 52%, white 94%, evenly between; blurred by 12 DIPs (a deviation) | `NSGlassEffectView`, measured by others (egoist/mygo, pull request 136) |

A light colour of one's own is the same even coat. A deep one is lit as the cover's card in Control
Center is, and Glass and Clear are Control Center's own.

## Data

In `shell-core/src/sonari/start/`, no OS or drawing code, everything `#[serde(default)]`:

- `StartPages { pages, current }` in `SonariSettings::start_pages`. Empty (every file of today) means
  today's page.
- `StartBoard { name, widgets, background, blur, dim, grid, margin, look }`.
- `Widget { id, kind, place, look, title, locked }`.
- `Place { x, y, w, h }` in DIPs. `x` counts from the page's middle and `y` from its top, so the page
  stays centred in a window of any width, as today.
- `WidgetKind` is an enum with each kind's own options. A kind that this version does not know is
  kept as it was written and not drawn, so going back a version loses nothing. The same goes for
  anything else on a page that cannot be read: it is set aside and written again as it was.
- `WidgetLook { glass, depth, tint, corner, accent }`, each optional: what is not set follows the page.

**Today's page survives like this** *(call)*: while `pages` is empty, the present geometry lays the
page out, with sections that grow with their contents and disappear when empty. The first edit turns
what is on screen into widgets with the same rectangles, to the DIP. Reset goes back to empty.

**Two windows** are two processes that write one file. Before a window writes, and when it is gone back
to, it takes in what the other did since: all of it if nothing was changed here; if not, what is here
stays, with the texts and lists changed only there and the widgets and pages added there. Which page is in
front is each window's own.

## Layout engine

Pure functions with unit tests, in the same folder:

- **Snapping.** While dragging, an edge or centre within 8 DIPs of another widget's, of the page's
  middle or of its margins goes there, and says which guide to draw. Otherwise it goes to the grid
  (8, 16 or 24 DIPs, or free). Alt drags without snapping.
- **Making room.** Nothing overlaps at rest. The widget held wins; those under it move the shortest way
  that is free, then push the next ones. Locked widgets never move: others go around them. While the
  widget is only held, the others show where they would go and come back if it leaves.
- **Sizes.** S, M, L and XL per kind, plus dragging any edge or corner between the kind's least and most.
- **Narrow windows.** Widgets are first brought inside the margins, then settled downwards by the same
  rule. That is only shown, never saved, until something is moved there.
- **Undo.** Each finished gesture is one step; 100 steps, kept while the window is open, so what a context
  menu did can be undone too, without going into edit mode. What is written in a note or ticked in a list
  while the page is not being arranged is no step, and is never lost by undoing one.
- **Limits.** 200 widgets a page and 12 pages. A file that already has more keeps them.

## What can be done

**Edit mode** opens from Customize or a context menu. Done leaves it, and so does Escape, a step at a
time: what is held, what is written, what is chosen, the panel, then edit mode. Its bar stands at the
foot of the page, where it covers no widget of the first rows.

- Drag, resize, duplicate (Ctrl+D or Ctrl+drag), delete, lock, undo and redo.
- Select with Shift or Ctrl+click, or a rectangle; Ctrl+A. Align (six ways), distribute, same size.
- Arrows move by the grid, Shift+arrows by five steps, Alt+arrows resize. Tab goes from one to the next.
- Copy and paste widgets between pages.

**Context menus.** On a widget: edit (its look and options), size, title, lock, duplicate, move to page,
remove. On the empty page: add widget, edit the page, paste, undo, background, templates, tidy up, go to
page, new page. The rest (grid, margins, export, import, reset) is in the panel's Page tab.

**Gallery.** A glass panel with search, categories, and live previews at each size. Click adds in the first
free place; dragging puts it where it is dropped.

**Per widget.** Clear, tinted or solid glass; depth; tint colour; corner radius; accent; title on or off;
its own options.

**Per page.** Background (today's four, plus a colour and a gradient), blur, dimming,
grid, margins, default look, several pages with dots and Ctrl+Page Up/Down, templates (Classic, Minimal,
Focus, Dashboard, Reader), reset, export and import as a `.json` file. Neither way does that file carry a path, a folder or a city:
one from someone else could point at a server of theirs, or turn the weather on.

## Widgets

| Group | Widgets |
| --- | --- |
| Browsing | Search, Favorites, a folder of favorites, one shortcut, Frequently Visited, Recently Closed, Reading List, open tabs, downloads |
| Time | Clock (digital or analogue), world clocks, date, month calendar, countdown to a day, timer, stopwatch |
| Writing | Note, to-do list |
| Pictures | Photo, slideshow of a folder |
| Computer | Sonari Now, processor and memory of the PC, now playing |
| Outside | Weather |

World clocks, timers and the media session reuse what Calendar and Control Center already have in Mako.

**Weather** *(call)*: Open-Meteo needs no account or key. It is off until the widget is added and the user
agrees to a sheet that says what is sent: the name typed when searching for a city, then that city's
coordinates, rounded to 0.1 degree. The service sees the computer's internet address, as any site does.
Answers are asked for in gzip alone, as WinHTTP cannot read the kind of `deflate` it sends. No location from
Windows, no identifier, nothing in private windows; a city is asked for every 30 minutes at most, or 5 after
a request that failed, and only while the page is seen. Its free plan is for non-commercial use, so it must
go if Mako is ever sold.

**Private windows** have no Start Page since 2026-12-23: a page of their own (`private_page.rs`), with no widgets.

## What is read over a picture

Words are light or dark by what is behind the widgets, all of them alike on a page: the light under each
is measured and weighed by its area. They are white up to 0.40 in the dark theme and up to 0.28 in the
light one. A widget they could not be read on goes its own way: above 0.35 on a page of white words, up to
0.24 on one of dark words. Each edge gives 0.03 before it turns back, so nothing blinks while dragging.

## Idle

A clock without seconds wakes once a minute; one with seconds, a timer or a stopwatch once a second, only
its own rectangle drawn. Everything stops when the page is not seen or the window is minimised.

## Stages

Each one compiles, passes the tests and can be shipped by itself.

1. **Glass.** Today's page on Control Center's glass, in the same places.
2. **Canvas.** Data, layout engine, the first edit, edit mode: drag, snap, make room, resize, undo, lock,
   delete, keyboard, multi-select, reset.
3. **Gallery and the first new widgets.** Clock, date, calendar, note, to-do, shortcut, folder, photo.
4. **Looks.** Per widget and per page, pages, templates, export and import.
5. **The rest.** World clocks, countdown, timer, stopwatch, open tabs, downloads, slideshow, PC stats,
   now playing, weather.

## Not in it

- Third-party widgets or web content inside a widget: that would run other people's code on the Start Page.
- Widgets on top of one another *(call)*: glass over glass reads badly and costs a second pass.

## Tests

- Unit: snapping, making room (nothing overlaps, locked ones stay, the result does not depend on list
  order), narrow windows, undo, the first edit keeping every rectangle, files of today and unknown kinds.
- Pictures: light and dark at 1x, 1.5x and 2x through the real shader, without a window.
- Processor and graphics use at rest, and frame times while dragging, on the second monitor.

Measured on 2026-12-22 (release build, 1920x1080, second monitor, 60 Hz):

| What | Took |
| --- | --- |
| A page with no gauges, 12 s | 0 ms of processor, 0% of graphics, 1 frame |
| A page with gauges and what plays, 12 s | 31 ms of processor, at most 0.15% of graphics, 13 frames |
| A frame while scrolling, 1100x640 | 1.4 ms, 1.8 ms at the 95th percentile |
| A frame while dragging on a page of 15 widgets | 6.5 ms, 9.0 ms at the 95th percentile |

## Left out

- A long press on a widget does not begin edit mode: the context menu and Customize do.
- Widgets are not copied from one window to another, nor is a folder of pictures a page's background (the
  slide show widget has one).
