"""Makes the emoji picker's list and its names, from Unicode's own data.

    python scripts/emoji-names.py <folder>

`folder` holds `emoji-test.txt` (unicode-org/cldr) and, for each language, `<lang>.json` and
`<lang>.derived.json`: CLDR's `annotations` and `annotationsDerived` (unicode-org/cldr-json).
Writes `shell/shell-core/src/i18n/emoji/`: `list.txt`, a line for each emoji under a line for its
group, and `<lang>.txt`, its name and search words on the same line number of that language's own.
The order and the groups are the ones `list.txt` has already, which are macOS's; an emoji that is
new goes after the one before it in Unicode's order. `symbols.txt` is kept by hand.
"""

import json
import pathlib
import re
import sys

LANGS = {"en": "en_us", "pt": "pt_br", "de": "de_de", "es": "es_es", "fr": "fr_fr", "it": "it_it"}
GROUPS = {
    "Smileys & Emotion": "people",
    "People & Body": "people",
    "Animals & Nature": "nature",
    "Food & Drink": "food",
    "Activities": "activity",
    "Travel & Places": "travel",
    "Objects": "objects",
    "Symbols": "symbols",
    "Flags": "flags",
}
TONES = [0x1F3FB, 0x1F3FC, 0x1F3FD, 0x1F3FE, 0x1F3FF]
OUT = pathlib.Path(__file__).resolve().parent.parent / "shell/shell-core/src/i18n/emoji"


def bare(points):
    """The emoji without what only asks for a look: its tone and the picture selector."""
    return tuple(p for p in points if p != 0xFE0F and p not in TONES)


def read_list(path):
    groups, toned = {}, {}
    group = None
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.startswith("# group:"):
            group = GROUPS.get(line.split(":", 1)[1].strip())
        found = re.match(r"([0-9A-F ]+?)\s*; fully-qualified", line)
        if not found or group is None:
            continue
        points = tuple(int(p, 16) for p in found[1].split())
        tones = [p for p in points if p in TONES]
        if not tones:
            groups.setdefault(group, []).append(points)
        elif all(t == TONES[0] for t in tones):
            toned.setdefault(bare(points), points)
    return groups, toned


def placed(groups):
    """The same emojis in the order and the groups of the list there is, the new ones beside those
    they follow in Unicode's."""
    now, group = {name: [] for name in groups}, None
    known = {bare(points): points for its in groups.values() for points in its}
    for line in (OUT / "list.txt").read_text(encoding="utf-8").splitlines():
        if line.startswith("@"):
            group = now[line[1:]]
        elif points := known.get(bare(int(p, 16) for p in line.split("=")[0].split())):
            group.append(points)
    before = None
    for its in groups.values():
        for points in its:
            if not any(points in there for there in now.values()):
                home = next(there for there in now.values() if before in there)
                home.insert(home.index(before) + 1, points)
            before = points
    return now


def names(folder, lang):
    both = {}
    for name, key in ((f"{lang}.derived.json", "annotationsDerived"), (f"{lang}.json", "annotations")):
        both.update(json.loads((folder / name).read_text(encoding="utf-8"))[key]["annotations"])
    return both


def line_of(entry):
    """`name|word|word`: the words the name does not have already."""
    name = " ".join(entry["tts"][0].split())
    words, seen = [], name.casefold()
    for word in entry.get("default", []):
        word = " ".join(word.split())
        if word.casefold() not in seen and "|" not in word:
            words.append(word)
            seen += "|" + word.casefold()
    return "|".join([name, *words])


def main():
    folder = pathlib.Path(sys.argv[1])
    groups, toned = read_list(folder / "emoji-test.txt")
    groups = placed(groups)
    lines, order = [], []
    for group in dict.fromkeys(GROUPS.values()):
        lines.append(f"@{group}")
        for points in groups[group]:
            text = " ".join(f"{p:X}" for p in points)
            with_tone = toned.get(bare(points))
            if with_tone:
                text += "=" + " ".join("T" if p in TONES else f"{p:X}" for p in with_tone)
            lines.append(text)
            order.append("".join(chr(p) for p in points if p != 0xFE0F))
    OUT.mkdir(parents=True, exist_ok=True)
    write = lambda name, text: (OUT / name).write_bytes(("\n".join(text) + "\n").encode())
    write("list.txt", lines)
    english = names(folder, "en")
    for lang, file in LANGS.items():
        its = names(folder, lang)
        missing = [e for e in order if e not in its]
        write(f"{file}.txt", [line_of(its.get(e) or english[e]) for e in order])
        print(file, len(order), "emojis,", len(missing), "with no name of its own", (OUT / f"{file}.txt").stat().st_size, "bytes")


main()
