# TODO

## Glass: cheaper frames, at the monitor's full rate

`mako-shell` averages about 1% of the processor on an 8-core PC (16% of one thread), most of it the
live glass of the menu bar and the Dock being captured and drawn again as something moves behind.

- It has to keep following the monitor's refresh rate. With fewer frames what is behind the glass
  looks wrong, and glass put to rest glitches when the screen suddenly moves.
- So each frame has to cost less: capture and draw only what changed, take less area, share what two
  surfaces on one display do twice, skip passes whose result is not seen.
- Measure first, by thread and by cause: a video behind, a window dragged, only the pointer, nothing.

## Sonari: downloads as good as a download manager's

Bring what [AB Download Manager](https://github.com/amir1376/ab-download-manager) does together with
Sonari's own downloads, in Sonari's look. It is written in Kotlin and licensed Apache-2.0; its ideas
are written anew in Rust, and none of its code is in Sonari.

Done: a file in several parts at once, and one that goes on after Sonari was closed
(`sonari/in_parts.rs`, `shell-core/src/sonari/parts.rs`), with the engine's own download as the way
back (`sonari/web_files.rs`).

- A speed limit, for all of them and for one.
- Queues, and hours in which they run.
- Files that were stopped going on by themselves when Sonari opens, if wanted.
