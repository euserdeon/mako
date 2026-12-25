# Disks

The 3D icons of the Finder's disks: inside the computer (`hard`), on a cable (`external`), CD and
DVD (`optical`) and of the network (`server`). They are Mako's own: every shape is made by
`build.py`, with no picture, model or texture of anybody else.

```powershell
python build.py renders/hard.png 640 110 hard   # and external, optical, server
python pack.py renders
```

`build.py` needs Blender as a Python module (`bpy`) and draws on four threads of the processor.
`pack.py` needs Pillow and numpy, and writes `shell/finder-render/src/disks/*.bgra`, which the
program carries.
