# App icons

1000 app icons in macOS's Liquid Glass style, for Mako's Dock, launcher, Alt+Tab and Spotlight.
Mako does not read them yet.

| File | What it is |
| --- | --- |
| `<slug>.icns` | The icon, with pictures of 16, 32, 64, 128, 256, 512 and 1024 px |
| `png/<slug>.png` | The same at 1024 px |
| `source/<slug>.svg` | The logo as it was downloaded, unchanged |
| `icons.json` | The table: each app's tile, symbol, size and position, and where its logo came from and under what terms |
| `build.py` | The recipe (the constants at its top) and the tool that makes the icons |
| `review.py` | Reads every `.icns` back, checks it and writes `review.html` |
| `review.html` | All icons, numbered, on a light and on a dark background |

To change one icon, edit its row in `icons.json`. To change the style, edit the constants in
`build.py`. Then:

```powershell
python build.py discord; python review.py
```

Without names, `build.py` makes all of them. It needs Pillow, numpy and Playwright for Python, and
a Chromium browser (`BROWSER`, at the top of `build.py`).

## Trademarks

The logos are trademarks of their owners. The licences in `icons.json` cover the drawing of the SVG
only, not the right to use the mark, and some makers do not allow their logo to be changed
(Image-Line says so for FL Studio). Rows marked "no licence given" or "non-free" have no
licence at all. Check this before publishing the folder.
