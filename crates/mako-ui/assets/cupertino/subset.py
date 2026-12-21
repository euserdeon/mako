"""Cuts the Cupertino Icons font down to the icons Mako uses, and writes their names for Rust.

    python subset.py <CupertinoIcons.ttf> <icons.dart>

The font is `assets/CupertinoIcons.ttf` of the `cupertino_icons` package on pub.dev (MIT, see LICENSE
here); the names are in Flutter's `packages/flutter/lib/src/cupertino/icons.dart`. To use another
icon, add its name to NAMES and run this again. Needs `fonttools`.
"""
import pathlib
import re
import sys

from fontTools import subset

NAMES = """
alarm arrow_clockwise arrow_down_circle arrow_right_arrow_left equal arrow_up_left_arrow_down_right
arrow_up_right_square arrow_uturn_left arrow_uturn_right backward_fill battery_empty battery_full
bell_fill bell_slash_fill bluetooth bolt bolt_fill calendar camera_viewfinder checkmark checkmark_square chevron_down
chevron_left chevron_left_slash_chevron_right chevron_right chevron_up circle_lefthalf_fill clock cloud
desktopcomputer doc doc_fill doc_on_clipboard doc_on_clipboard_fill doc_on_doc ellipsis_circle eye
eye_slash film folder folder_badge_plus forward_fill gear_alt gear_alt_fill globe headphones hourglass house
house_fill info_circle list_bullet lock lock_fill lock_shield macwindow minus_circle moon moon_fill
music_note pause_fill pencil person_fill photo pin pin_slash play_fill plus plus_square_on_square power
question_circle rectangle_dock rectangle_on_rectangle rectangle_split_3x1 rectangle_stack rocket_fill scissors search share
slider_horizontal_3 speaker_2_fill speaker_slash_fill square_arrow_right square_grid_2x2
square_grid_2x2_fill square_lefthalf_fill square_righthalf_fill square_split_2x1 square_stack_3d_up
stopwatch sun_max_fill tag timer trash trash_slash tray tv uiwindow_split_2x1 viewfinder wifi
wifi_slash xmark xmark_circle xmark_octagon
""".split()

here = pathlib.Path(__file__).parent
font, dart = sys.argv[1:3]
found = dict(re.findall(r"static const IconData (\w+) = IconData\(\s*0x([0-9a-fA-F]+)", pathlib.Path(dart).read_text("utf-8")))
missing = [name for name in NAMES if name not in found]
assert not missing, missing
options = subset.Options(layout_features=[], name_IDs=["*"], hinting=False, notdef_outline=False)
cut = subset.load_font(font, options)
subsetter = subset.Subsetter(options)
subsetter.populate(unicodes=[int(found[name], 16) for name in NAMES])
subsetter.subset(cut)
subset.save_font(cut, here / "CupertinoIcons.ttf", options)
lines = [f"pub const {name.upper()}: char = '\\u{{{found[name].lower()}}}';\n" for name in sorted(NAMES)]
(here.parents[1] / "src" / "cupertino" / "names.rs").write_text(
    "//! Written by `assets/cupertino/subset.py`.\n\n" + "".join(lines), "utf-8", newline="\n")
print(len(NAMES), "icons,", (here / "CupertinoIcons.ttf").stat().st_size, "bytes")
