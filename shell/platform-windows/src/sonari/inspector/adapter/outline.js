// What a canvas is drawing the outline of. No engine but WebKit tells it, so it is followed as it is made: here,
// where a recording is played again, and in the page, for the paths it keeps.
"use strict";
/// Its text also runs in the page (see `Mako.easel`): it uses nothing from outside.
Mako.outline = function() {
    const TURN = Math.PI * 2, close = (a, b) => Math.abs(a - b) < 1e-9;
    /// Lines, curves and ends, kept as they fall on the canvas. `m` is where the pen's own measures fall: a b c d e f.
    class Outline {
        constructor(from) { this.all = from ? from.all.map((s) => [...s]) : []; this.m = [1, 0, 0, 1, 0, 0]; this.at = from?.at; this.from = from?.from; }
        put(x, y) { const [a, b, c, d, e, f] = this.m; return [a * x + c * y + e, b * x + d * y + f]; }
        /// Where the pen is, in its own measures.
        here() {
            if (!this.at)
                return undefined;
            const [a, b, c, d, e, f] = this.m, whole = a * d - b * c, x = this.at[0] - e, y = this.at[1] - f;
            return whole ? [(d * x - c * y) / whole, (a * y - b * x) / whole] : [0, 0];
        }
        beginPath() { this.all = []; this.at = this.from = undefined; }
        moveTo(x, y) { this.at = this.from = this.put(x, y); this.all.push(["M", ...this.at]); }
        lineTo(x, y) { if (!this.at) return this.moveTo(x, y); this.at = this.put(x, y); this.all.push(["L", ...this.at]); }
        bezierCurveTo(x1, y1, x2, y2, x, y) { if (!this.at) this.moveTo(x1, y1); this.at = this.put(x, y); this.all.push(["C", ...this.put(x1, y1), ...this.put(x2, y2), ...this.at]); }
        quadraticCurveTo(x1, y1, x, y) {
            if (!this.at) this.moveTo(x1, y1);
            const [x0, y0] = this.here();
            this.bezierCurveTo(x0 + (x1 - x0) * 2 / 3, y0 + (y1 - y0) * 2 / 3, x + (x1 - x) * 2 / 3, y + (y1 - y) * 2 / 3, x, y);
        }
        closePath() { if (this.at) { this.all.push(["Z"]); this.at = this.from; } }
        rect(x, y, w, h) { this.moveTo(x, y); this.lineTo(x + w, y); this.lineTo(x + w, y + h); this.lineTo(x, y + h); this.closePath(); }
        roundRect(x, y, w, h, radii = 0) {
            const list = (typeof radii === "object" && Symbol.iterator in radii ? [...radii] : [radii]).map((r) => typeof r === "object" ? [r.x || 0, r.y || 0] : [Number(r), Number(r)]);
            const [a, b, c, d] = list.length === 1 ? [list[0], list[0], list[0], list[0]] : list.length === 2 ? [list[0], list[1], list[0], list[1]] : list.length === 3 ? [list[0], list[1], list[2], list[1]] : list;
            const W = Math.abs(w), H = Math.abs(h), fit = Math.min(1, W / (a[0] + b[0]) || 1, H / (b[1] + c[1]) || 1, W / (c[0] + d[0]) || 1, H / (d[1] + a[1]) || 1), sx = Math.sign(w) || 1, sy = Math.sign(h) || 1;
            const k = 0.5522847498, p = (u, v) => [x + sx * u, y + sy * v], r = [a, b, c, d].map((q) => [q[0] * fit, q[1] * fit]);
            const bend = (...points) => this.bezierCurveTo(...points.flat());
            this.moveTo(...p(r[0][0], 0));
            this.lineTo(...p(W - r[1][0], 0)); bend(p(W - r[1][0] * (1 - k), 0), p(W, r[1][1] * (1 - k)), p(W, r[1][1]));
            this.lineTo(...p(W, H - r[2][1])); bend(p(W, H - r[2][1] * (1 - k)), p(W - r[2][0] * (1 - k), H), p(W - r[2][0], H));
            this.lineTo(...p(r[3][0], H)); bend(p(r[3][0] * (1 - k), H), p(0, H - r[3][1] * (1 - k)), p(0, H - r[3][1]));
            this.lineTo(...p(0, r[0][1])); bend(p(0, r[0][1] * (1 - k)), p(r[0][0] * (1 - k), 0), p(r[0][0], 0));
            this.closePath(); this.moveTo(x, y);
        }
        arc(x, y, r, a, b, back) { this.ellipse(x, y, r, r, 0, a, b, back); }
        ellipse(x, y, rx, ry, lean, a, b, back = false) {
            let sweep = b - a;
            if (back) sweep = -sweep;
            sweep = sweep >= TURN || close(sweep, TURN) ? TURN : ((sweep % TURN) + TURN) % TURN;
            if (back) sweep = -sweep;
            const cos = Math.cos(lean), sin = Math.sin(lean), spot = (u, v) => [x + rx * u * cos - ry * v * sin, y + rx * u * sin + ry * v * cos];
            this.lineTo(...spot(Math.cos(a), Math.sin(a)));
            const parts = Math.ceil(Math.abs(sweep) / (Math.PI / 2) - 1e-9), step = sweep / parts, k = 4 / 3 * Math.tan(step / 4);
            for (let i = 0; i < parts; ++i) {
                const s = a + i * step, e = s + step;
                this.bezierCurveTo(...spot(Math.cos(s) - k * Math.sin(s), Math.sin(s) + k * Math.cos(s)), ...spot(Math.cos(e) + k * Math.sin(e), Math.sin(e) - k * Math.cos(e)), ...spot(Math.cos(e), Math.sin(e)));
            }
        }
        arcTo(x1, y1, x2, y2, r) {
            if (!this.at) this.moveTo(x1, y1);
            const [x0, y0] = this.here(), ax = x0 - x1, ay = y0 - y1, bx = x2 - x1, by = y2 - y1, la = Math.hypot(ax, ay), lb = Math.hypot(bx, by), cross = ax * by - ay * bx;
            if (!la || !lb || !r || close(cross, 0))
                return this.lineTo(x1, y1);
            const half = Math.acos(Math.max(-1, Math.min(1, (ax * bx + ay * by) / (la * lb)))) / 2, far = r / Math.tan(half), mid = r / Math.sin(half);
            const ux = ax / la + bx / lb, uy = ay / la + by / lb, l = Math.hypot(ux, uy), cx = x1 + ux / l * mid, cy = y1 + uy / l * mid;
            this.arc(cx, cy, r, Math.atan2(y1 + ay / la * far - cy, x1 + ax / la * far - cx), Math.atan2(y1 + by / lb * far - cy, x1 + bx / lb * far - cx), cross > 0);
        }
        /// Another one, moved by `m`.
        add(other, m = [1, 0, 0, 1, 0, 0]) {
            const mine = this.m;
            this.m = m;
            for (const [what, ...n] of other.all) {
                const moved = [];
                for (let i = 0; i < n.length; i += 2) moved.push(...this.put(n[i], n[i + 1]));
                this.all.push([what, ...moved]);
                if (moved.length) this.at = moved.slice(-2);
                if (what === "M") this.from = this.at;
                if (what === "Z") this.at = this.from;
            }
            this.m = mine;
        }
        /// A path as it is written: whatever cannot be read ends it, as it does where it is drawn.
        static read(text) {
            const it = new Outline, says = /([MLHVCSQTAZ])|([-+]?(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?)|[\s,]+|[^]/gi, takes = {M: 2, L: 2, H: 1, V: 1, C: 6, S: 4, Q: 4, T: 2, A: 7, Z: 0};
            const tokens = [];
            for (let found; (found = says.exec(text));) {
                if (found[1]) tokens.push(found[1]);
                else if (found[2] !== undefined) {
                    // The two turns of an arc may be written with nothing between them and what follows.
                    const of = tokens.findLastIndex((t) => typeof t === "string"), nth = (tokens.length - of - 1) % 7;
                    if (/a/i.test(tokens[of]) && (nth === 3 || nth === 4) && found[2].length > 1) { says.lastIndex -= found[2].length - 1; tokens.push(Number(found[2][0])); } else tokens.push(Number(found[2]));
                } else if (/[^\s,]/.test(found[0])) break;
            }
            let bend, turn;
            for (let i = 0; i < tokens.length;) {
                let what = tokens[i++];
                if (typeof what !== "string") return it;
                const near = what === what.toLowerCase();
                what = what.toUpperCase();
                if (!it.at && what !== "M") return it;
                for (let first = true; first || typeof tokens[i] === "number"; first = false) {
                    const n = tokens.slice(i, i + takes[what]);
                    if (n.length < takes[what] || n.some((v) => typeof v !== "number")) return it;
                    i += n.length;
                    const [x0, y0] = it.at || [0, 0], [dx, dy] = near ? [x0, y0] : [0, 0], at = (k) => [n[k] + dx, n[k + 1] + dy], was = [bend, turn];
                    bend = turn = undefined;
                    switch (what) {
                    case "M": if (first) it.moveTo(...at(0)); else it.lineTo(...at(0)); break;
                    case "L": it.lineTo(...at(0)); break;
                    case "H": it.lineTo(n[0] + dx, y0); break;
                    case "V": it.lineTo(x0, n[0] + dy); break;
                    case "C": it.bezierCurveTo(...at(0), ...at(2), ...at(4)); bend = at(2); break;
                    case "S": it.bezierCurveTo(...(was[0] ? [2 * x0 - was[0][0], 2 * y0 - was[0][1]] : [x0, y0]), ...at(0), ...at(2)); bend = at(0); break;
                    case "Q": it.quadraticCurveTo(...at(0), ...at(2)); turn = at(0); break;
                    case "T": turn = was[1] ? [2 * x0 - was[1][0], 2 * y0 - was[1][1]] : [x0, y0]; it.quadraticCurveTo(...turn, ...at(0)); break;
                    case "A": it.sweep(x0, y0, Math.abs(n[0]), Math.abs(n[1]), n[2] * Math.PI / 180, n[3], n[4], ...at(5)); break;
                    case "Z": it.closePath(); break;
                    }
                    if (what === "Z") break;
                }
            }
            return it;
        }
        /// An arc between two points, as it is written in a path.
        sweep(x0, y0, rx, ry, lean, large, on, x, y) {
            if (x0 === x && y0 === y) return;
            if (!rx || !ry) return this.lineTo(x, y);
            const cos = Math.cos(lean), sin = Math.sin(lean), hx = (x0 - x) / 2, hy = (y0 - y) / 2, u = cos * hx + sin * hy, v = cos * hy - sin * hx;
            const grow = Math.sqrt(Math.max(1, (u / rx) ** 2 + (v / ry) ** 2)), a = rx * grow, b = ry * grow;
            const k = (large !== on && (large || on) && !(large && on) ? 1 : -1) * Math.sqrt(Math.max(0, (a * a * b * b - a * a * v * v - b * b * u * u) / (a * a * v * v + b * b * u * u)));
            const cu = k * a * v / b, cv = -k * b * u / a, cx = cos * cu - sin * cv + (x0 + x) / 2, cy = sin * cu + cos * cv + (y0 + y) / 2;
            this.ellipse(cx, cy, a, b, lean, Math.atan2((v - cv) / b, (u - cu) / a), Math.atan2((-v - cv) / b, (-u - cu) / a), !on);
            this.at = this.put(x, y);
        }
        /// As a path is written, moved by `m`.
        text(m) {
            const said = new Outline;
            said.add(this, m);
            return said.all.map(([what, ...n]) => what + n.map((v) => +v.toFixed(4)).join(" ")).join("");
        }
    }
    return Outline;
};
Mako.Outline = Mako.outline();
Mako.PATHS = ["moveTo", "lineTo", "bezierCurveTo", "quadraticCurveTo", "closePath", "rect", "roundRect", "arc", "ellipse", "arcTo"];

(() => {
    // The canvases a recording is played on again are asked for their outline, and given one.
    const kept = new WeakMap, of = (context) => { if (!kept.has(context)) kept.set(context, {now: new Mako.Outline}); return kept.get(context); };
    const matrix = (context) => { const {a, b, c, d, e, f} = context.getTransform(); return [a, b, c, d, e, f]; };
    const placed = (context) => { const {now} = of(context); now.m = matrix(context); return now; };
    let follows = false;
    /// From here on. Nothing else of the inspector asks for it, so it starts with the first recording there is.
    Mako.follow = () => {
        if (follows)
            return;
        follows = true;
        for (const Kind of [CanvasRenderingContext2D, OffscreenCanvasRenderingContext2D]) {
            for (const name of [...Mako.PATHS, "beginPath", "reset"]) {
                const own = Kind.prototype[name];
                if (own) Kind.prototype[name] = function(...given) {
                    const said = own.apply(this, given), it = of(this);
                    if (name === "beginPath" || name === "reset") { it.now.beginPath(); it.set = undefined; } else placed(this)[name](...given);
                    return said;
                };
            }
            // What a recording's state is told by, under the names it had once.
            for (const [name, now] of [["webkitImageSmoothingEnabled", "imageSmoothingEnabled"], ["webkitLineDash", null], ["webkitLineDashOffset", "lineDashOffset"]])
                if (!(name in Kind.prototype)) Object.defineProperty(Kind.prototype, name, {configurable: true, get() { return now ? this[now] : this.getLineDash(); }, set(value) { if (now) this[now] = value; else this.setLineDash(value); }});
            // What was given as the outline is what is drawn when none is said.
            for (const name of ["fill", "stroke", "clip", "isPointInPath", "isPointInStroke"]) {
                const own = Kind.prototype[name];
                Kind.prototype[name] = function(...given) {
                    const {set} = of(this);
                    return set && !(given[0] instanceof Path2D) ? own.call(this, new Path2D(of(this).now.text(back(matrix(this)))), ...given) : own.apply(this, given);
                };
            }
        }
    };
    const back = ([a, b, c, d, e, f]) => { const whole = a * d - b * c || 1; return [d / whole, -b / whole, -c / whole, a / whole, (c * f - d * e) / whole, (b * e - a * f) / whole]; };
    const file = InspectorFrontendHost.getPath;
    Object.assign(InspectorFrontendHost, {
        getPath(it) {
            if (it instanceof File) return file(it);
            const text = of(it).now.text(back(matrix(it))), path = new Path2D(text);
            path.__data = text;
            path.__outline = new Mako.Outline(of(it).now);
            return path;
        },
        setPath(context, path) {
            const it = of(context);
            if (path.__outline) it.now = new Mako.Outline(path.__outline);
            else { it.now = new Mako.Outline; it.now.add(Mako.Outline.read(path.__data || ""), matrix(context)); }
            it.set = true;
        },
        getCurrentX: (context) => placed(context).here()?.[0] ?? 0,
        getCurrentY: (context) => placed(context).here()?.[1] ?? 0,
    });
})();
