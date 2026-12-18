# TODO

## Glass: cheaper frames, at the monitor's full rate

`mako-shell` averages about 1% of the processor on an 8-core PC (16% of one thread), most of it the
live glass of the menu bar and the Dock being captured and drawn again as something moves behind.

- It has to keep following the monitor's refresh rate. With fewer frames what is behind the glass
  looks wrong, and glass put to rest glitches when the screen suddenly moves.
- So each frame has to cost less: capture and draw only what changed, take less area, share what two
  surfaces on one display do twice, skip passes whose result is not seen.
- Measure first, by thread and by cause: a video behind, a window dragged, only the pointer, nothing.
