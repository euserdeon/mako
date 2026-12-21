"""Reads every .icns back, checks the pictures in it, and writes review.html from them.

    python review.py

The page shows what is inside the .icns files, not the PNGs next to them.
"""
import base64, html, io, json, struct, sys
from pathlib import Path

import numpy as np
from PIL import Image

from build import CANVAS, HERE, ICNS, TILE


def read_icns(path):
    data = path.read_bytes()
    if data[:4] != b"icns" or struct.unpack(">I", data[4:8])[0] != len(data):
        raise ValueError("bad header or length")
    at, found = 8, {}
    while at < len(data):
        kind, size = data[at:at + 4].decode(), struct.unpack(">I", data[at + 4:at + 8])[0]
        if size < 8 or at + size > len(data):
            raise ValueError(f"bad part {kind}")
        found[kind] = data[at + 8:at + size]
        at += size
    return found


def check(slug):
    """Problems of one icon, and its pictures by side."""
    problems, pictures = [], {}
    parts = read_icns(HERE / f"{slug}.icns")
    for kind, side in ICNS:
        if kind not in parts:
            problems.append(f"no {kind}")
            continue
        img = Image.open(io.BytesIO(parts[kind]))
        img.load()
        if img.format != "PNG" or img.mode != "RGBA" or img.size != (side, side):
            problems.append(f"{kind}: {img.format} {img.mode} {img.size}")
            continue
        a = np.asarray(img)[..., 3]
        if max(a[0, 0], a[0, -1], a[-1, 0], a[-1, -1]) > 0:
            problems.append(f"{kind}: corners are not transparent")
        if a[side // 2, side // 2] < 250:
            problems.append(f"{kind}: the middle is not solid")
        pictures[side] = img
    big = np.asarray(pictures[1024]).astype(int)
    inset = (CANVAS - TILE) // 2
    if big[CANVAS // 2, inset - 60:inset - 45, 3].max() > 40:
        problems.append("something sticks out of the tile")
    png = np.asarray(Image.open(HERE / "png" / f"{slug}.png").convert("RGBA"))
    if not np.array_equal(png, big):
        problems.append("the PNG next to it is another picture")
    # the symbol must stand out: compare the middle of the tile with a column beside the symbol
    tile = big[CANVAS // 2 - 250:CANVAS // 2 + 250, inset + 50:inset + 60, :3].mean(1)
    middle = big[CANVAS // 2 - 250:CANVAS // 2 + 250, CANVAS // 2 - 250:CANVAS // 2 + 250, :3]
    apart = np.abs(middle - tile[:, None, :]).sum(-1)
    if np.percentile(apart, 95) < 150:
        problems.append("weak contrast between symbol and tile")
    return problems, pictures


def data_url(img, side):
    b = io.BytesIO()
    img.resize((side, side), Image.LANCZOS).save(b, "WEBP", quality=90, alpha_quality=95)
    return "data:image/webp;base64," + base64.b64encode(b.getvalue()).decode()


PAGE = """<!DOCTYPE html>
<html lang="pt-BR"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Ícones do Mako: revisão</title>
<style>
:root{--light:#ececf1;--dark:#1c1c20;--ink:#1d1d22;--soft:#63636e;--line:#d3d3dc;--page:#f7f7fa}
*{box-sizing:border-box}
body{margin:0;background:var(--page);color:var(--ink);font:14px/1.4 "Segoe UI",system-ui,sans-serif}
header{position:sticky;top:0;z-index:2;display:flex;flex-wrap:wrap;gap:10px 18px;align-items:center;padding:12px 20px;background:var(--page);border-bottom:1px solid var(--line)}
h1{font-size:17px;font-weight:600;margin:0}
a{color:#2457c5}
header p{margin:0;color:var(--soft);flex:1 1 240px}
input,button{font:inherit;color:inherit;background:#fff;border:1px solid var(--line);border-radius:8px;padding:6px 10px}
button{cursor:pointer}button[aria-pressed=true]{background:var(--ink);color:#fff;border-color:var(--ink)}
:focus-visible{outline:2px solid #2f6fed;outline-offset:2px}
main{display:grid;grid-template-columns:repeat(auto-fill,minmax(304px,1fr));gap:12px;padding:16px 20px 40px}
figure{scroll-margin-top:76px;margin:0;border:1px solid var(--line);border-radius:12px;overflow:hidden;background:#fff}
figure button{display:grid;grid-template-columns:1fr 1fr;width:100%;padding:0;border:0;border-radius:0}
.half{display:flex;align-items:center;justify-content:center;gap:2px;height:132px}
.l{background:var(--light)}.d{background:var(--dark)}
.half img:first-child{width:104px;height:104px}.half img:last-child{width:48px;height:48px;margin-left:-4px}
figcaption{padding:7px 12px 9px;font-size:15px}figcaption b{display:inline-block;min-width:2.2em;font-variant-numeric:tabular-nums}
body.light figure button,body.dark figure button{grid-template-columns:1fr}
body.light .d,body.dark .l{display:none}
dialog{border:0;border-radius:16px;padding:0;max-width:94vw;background:#fff;color:var(--ink)}
dialog::backdrop{background:#0009}
.big{display:flex;flex-wrap:wrap}.big div{flex:1 1 280px;display:flex;justify-content:center;padding:14px}
.big img{width:min(400px,42vw);height:auto}
dialog footer{display:flex;gap:10px;align-items:center;padding:12px 16px}dialog footer span{flex:1;font-size:17px;font-weight:600}
</style></head><body>
<header><h1>Ícones do Mako</h1><p>%COUNT% ícones. Diga o número do que quer mudar. Clique num ícone para ver grande. <a href="#n701">Ir para os novos (701 em diante)</a></p>
<input id="q" type="search" placeholder="Nome ou número" aria-label="Procurar por nome ou número">
<span role="group" aria-label="Fundo"><button data-v="" aria-pressed="true">Os dois</button> <button data-v="light" aria-pressed="false">Claro</button> <button data-v="dark" aria-pressed="false">Escuro</button></span></header>
<main>%CELLS%</main>
<dialog><div class="big"><div class="l"><img alt=""></div><div class="d"><img alt=""></div></div>
<footer><span></span><button data-go="-1">Anterior</button><button data-go="1">Próximo</button><button data-go="0">Fechar</button></footer></dialog>
<script>
const F=[...document.querySelectorAll('figure')],D=document.querySelector('dialog');let at=0;
F.forEach(f=>f.querySelector('.d').innerHTML=f.querySelector('.l').innerHTML);   // each picture is in the file once
const show=i=>{at=(i+F.length)%F.length;const f=F[at];D.querySelectorAll('img').forEach(m=>m.src=f.querySelector('img').src);
D.querySelector('span').textContent=f.querySelector('figcaption').innerText};
F.forEach((f,i)=>f.querySelector('button').onclick=()=>{show(i);D.showModal()});
D.onclick=e=>{const g=e.target.dataset.go;if(e.target===D||g==='0')D.close();else if(g)show(at+ +g)};
D.onkeydown=e=>{if(e.key==='ArrowLeft')show(at-1);if(e.key==='ArrowRight')show(at+1)};
document.querySelectorAll('[data-v]').forEach(b=>b.onclick=()=>{document.body.className=b.dataset.v;
document.querySelectorAll('[data-v]').forEach(o=>o.setAttribute('aria-pressed',o===b))});
document.querySelector('#q').oninput=e=>{const q=e.target.value.trim().toLowerCase();
F.forEach((f,i)=>f.hidden=q&&!(/^\\d+$/.test(q)?String(i+1)===q:f.dataset.n.includes(q)))};
</script></body></html>
"""


def main():
    table = json.loads((HERE / "icons.json").read_text(encoding="utf8"))
    cells, bad = [], 0
    for n, icon in enumerate(table, 1):
        try:
            problems, pictures = check(icon["slug"])
        except Exception as e:
            problems, pictures = [str(e)], None
        if problems:
            bad += 1
            print(f"{n} {icon['slug']}: {'; '.join(problems)}")
        if pictures is None:
            continue
        name = html.escape(icon["name"])
        # cut to the tile and its shadow, so that 104 px on the page is mostly icon
        big = pictures[1024].crop((72, 72, 952, 952))
        pair = f'<img src="{data_url(big, 300)}" alt=""><img src="{data_url(pictures[1024], 96)}" alt="">'
        cells.append(f'<figure id="n{n}" data-n="{name.lower()} {icon["slug"]}"><button aria-label="Ver {name} grande"><span class="half l">{pair}</span>'
                     f'<span class="half d"></span></button><figcaption><b>{n}</b> {name}</figcaption></figure>')
    (HERE / "review.html").write_text(PAGE.replace("%COUNT%", str(len(cells))).replace("%CELLS%", "\n".join(cells)), encoding="utf8")
    print(f"{len(table)} icons, {bad} with problems")
    return bool(bad)


if __name__ == "__main__":
    sys.exit(main())
