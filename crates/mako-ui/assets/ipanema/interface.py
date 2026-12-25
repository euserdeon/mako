"""Cuts the interface's faces out of Mako iPanema: python interface.py <folder with the static .ttf files>

Three things change, and no drawing: the digits a text gets are the font's own tabular ones, as wide
as each other, so that a clock or a column of sizes stands still; the family is called by its name;
and a table of ours, `mkcm`, lists the usual letters as `cmap` lists them all, so that Mako starts
without reading the others (`text.rs`). Only Python itself is needed.
"""
import os
import struct
import sys

FACES = ["Regular", "SemiBold", "Bold", "Italic", "BoldItalic"]
DIGITS = "zero one two three four five six seven eight nine".split()
OLD, NEW = "Mako Sans", "Mako iPanema"
# The letters of the languages Mako speaks and of their neighbours, punctuation, currency, arrows.
USUAL = [(0x20, 0x17F), (0x2000, 0x206F), (0x20A0, 0x20BF), (0x2100, 0x214F), (0x2190, 0x21FF), (0x2200, 0x22FF)]


def tables(font):
    count = struct.unpack(">H", font[4:6])[0]
    found = {}
    for at in range(12, 12 + 16 * count, 16):
        tag, _, start, length = struct.unpack(">4sIII", font[at:at + 16])
        found[tag] = font[start:start + length]
    return found


def characters(cmap):
    """Which glyph each character has, from the full (format 12) part."""
    for at in range(4, 4 + 8 * struct.unpack(">H", cmap[2:4])[0], 8):
        start = struct.unpack(">I", cmap[at + 4:at + 8])[0]
        if struct.unpack(">H", cmap[start:start + 2])[0] == 12:
            groups = struct.unpack(">I", cmap[start + 12:start + 16])[0]
            found = {}
            for group in range(groups):
                first, last, glyph = struct.unpack(">III", cmap[start + 16 + 12 * group:start + 28 + 12 * group])
                found.update({first + i: glyph + i for i in range(last - first + 1)})
            return found
    sys.exit("no format 12 cmap")


def runs(chars):
    out = []
    for ch in sorted(chars):
        if out and ch == out[-1][1] + 1 and chars[ch] == out[-1][2] + ch - out[-1][0]:
            out[-1][1] = ch
        else:
            out.append([ch, ch, chars[ch]])
    return out


def cmap_of(chars):
    full = b"".join(struct.pack(">III", *run) for run in runs(chars))
    full = struct.pack(">HHIII", 12, 0, 16 + len(full), 0, len(full) // 12) + full
    near = runs({ch: glyph for ch, glyph in chars.items() if ch < 0xFFFF}) + [[0xFFFF, 0xFFFF, 0]]
    n = len(near)
    power = 1 << (n.bit_length() - 1)
    part = lambda values: struct.pack(f">{n}H", *values)
    small = struct.pack(">HHHH", 2 * n, 2 * power, power.bit_length() - 1, 2 * (n - power))
    small += part([r[1] for r in near]) + b"\0\0" + part([r[0] for r in near])
    small += part([(r[2] - r[0]) & 0xFFFF for r in near]) + bytes(2 * n)
    small = struct.pack(">HHH", 4, 6 + len(small), 0) + small
    head = struct.pack(">HH", 0, 4)
    first, second = 4 + 4 * 8, 4 + 4 * 8 + len(small)
    for platform, encoding, start in ((0, 3, first), (0, 4, second), (3, 1, first), (3, 10, second)):
        head += struct.pack(">HHI", platform, encoding, start)
    return head + small + full


def glyph_names(post):
    count = struct.unpack(">H", post[32:34])[0]
    index = struct.unpack(f">{count}H", post[34:34 + 2 * count])
    at, own = 34 + 2 * count, []
    while at < len(post):
        own.append(post[at + 1:at + 1 + post[at]].decode("latin1"))
        at += 1 + post[at]
    return {own[i - 258]: glyph for glyph, i in enumerate(index) if i >= 258}


def named(name):
    _, count, strings = struct.unpack(">HHH", name[:6])
    records, text = b"", b""
    for at in range(6, 6 + 12 * count, 12):
        platform, encoding, language, what, length, start = struct.unpack(">6H", name[at:at + 12])
        value = name[strings + start:strings + start + length]
        if platform in (0, 3) and what != 0:
            value = value.decode("utf-16be").replace(OLD, NEW).replace(OLD.replace(" ", ""), NEW.replace(" ", "")).encode("utf-16be")
        records += struct.pack(">6H", platform, encoding, language, what, len(value), len(text))
        text += value
    return struct.pack(">HHH", 0, count, 6 + len(records)) + records + text


def checksum(data):
    data += bytes(-len(data) % 4)
    return sum(struct.unpack(f">{len(data) // 4}I", data)) & 0xFFFFFFFF


def font_of(found):
    found[b"head"] = found[b"head"][:8] + bytes(4) + found[b"head"][12:]
    n = len(found)
    power = 1 << (n.bit_length() - 1)
    head = struct.pack(">IHHHH", 0x00010000, n, 16 * power, power.bit_length() - 1, 16 * (n - power))
    body, at = b"", 12 + 16 * n
    for tag in sorted(found):
        head += struct.pack(">4sIII", tag, checksum(found[tag]), at + len(body), len(found[tag]))
        body += found[tag] + bytes(-len(found[tag]) % 4)
    whole = bytearray(head + body)
    adjust = (0xB1B0AFBA - checksum(bytes(whole))) & 0xFFFFFFFF
    place = at + sum(len(found[t]) + -len(found[t]) % 4 for t in sorted(found) if t < b"head")
    whole[place + 8:place + 12] = struct.pack(">I", adjust)
    return bytes(whole)


def main(source):
    here = os.path.dirname(os.path.abspath(__file__))
    for face in FACES:
        with open(os.path.join(source, f"MakoSans-{face}.ttf"), "rb") as file:
            found = tables(file.read())
        chars, names = characters(found[b"cmap"]), glyph_names(found[b"post"])
        chars.update({ord("0") + i: names[f"{digit}.tf"] for i, digit in enumerate(DIGITS)})
        found[b"cmap"], found[b"name"] = cmap_of(chars), named(found[b"name"])
        usual = {ch: glyph for ch, glyph in chars.items() if any(a <= ch <= z for a, z in USUAL)}
        found[b"mkcm"] = cmap_of(usual)
        with open(os.path.join(here, f"MakoiPanema-{face}.ttf"), "wb") as file:
            file.write(font_of(found))


main(sys.argv[1])
