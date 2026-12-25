// Who stands by the page's canvases, in the page, while the Graphics tab is open. It is not seen from there: what it
// has to say it answers with when asked. No engine but WebKit tells of canvases, of what is drawn on them nor how.
"use strict";
/// Its text is what runs in the page: it uses nothing from outside but `{Swizzle, outline, PATHS, auto, KEY}`.
Mako.easel = function({Swizzle, outline, PATHS, auto, KEY}) {
    const root = globalThis, {apply, defineProperty, deleteProperty, getOwnPropertyDescriptor, getPrototypeOf, ownKeys} = Reflect, Outline = outline();
    const all = new Map, ids = new WeakMap, programs = new Map, programIds = new WeakMap, news = [], undo = [];
    const later = root.queueMicrotask.bind(root), clock = root.performance.now.bind(root.performance);
    let last = 0, wake, gone = false;
    const tell = (...said) => { if (gone) return; news.push(said); wake?.(); };
    const ends = new FinalizationRegistry(([what, id]) => { (what === "canvasRemoved" ? all : programs).delete(id); tell(what, id); });
    const named = (it) => Object.prototype.toString.call(it).slice(8, -1);
    const TYPES = {CanvasRenderingContext2D: "canvas-2d", OffscreenCanvasRenderingContext2D: "offscreen-canvas-2d", ImageBitmapRenderingContext: "bitmaprenderer", WebGLRenderingContext: "webgl", WebGL2RenderingContext: "webgl2", GPUCanvasContext: "webgpu"};
    const DRAWS = /^(clear|(multiD|d)raw(Range)?(Arrays|Elements).*|transferFromImageBitmap)$/;
    const mute = (run, or) => { try { return run(); } catch { return or; } };

    /// Puts `make(what was there)` in the place of `name`, on this one object only, and gives what takes it away again.
    const place = (on, name, make) => {
        const mine = getOwnPropertyDescriptor(on, name);
        let from = on, there;
        while (from && !(there = getOwnPropertyDescriptor(from, name))) from = getPrototypeOf(from);
        if (!there || mine && !mine.configurable)
            return () => {};
        defineProperty(on, name, {...make(there), configurable: true, enumerable: there.enumerable});
        return () => { mine ? defineProperty(on, name, mine) : deleteProperty(on, name); };
    };
    /// Runs `after(answer, what was given, on what)` once `name` was called on `on`.
    const hear = (on, name, after) => place(on, name, ({value: own}) => ({writable: true, value: new Proxy(own, {apply(own, that, given) { const said = apply(own, that, given); if (!gone) mute(() => after(said, given, that)); return said; }})}));

    // A stack as the engine has it, without us in it.
    const stack = (above) => {
        const {stackTraceLimit, prepareStackTrace} = Error, it = {};
        try {
            Error.stackTraceLimit = 50;
            Error.prepareStackTrace = (_, sites) => sites.map((s) => [s.getFunctionName() || "", s.getFileName() || "", s.getLineNumber() || 0, s.getColumnNumber() || 0]);
            Error.captureStackTrace(it, above);
            return Array.isArray(it.stack) ? it.stack : [];
        } catch {
            return [];
        } finally {
            Error.stackTraceLimit = stackTraceLimit;
            Error.prepareStackTrace = prepareStackTrace;
        }
    };

    // Pictures, as they are written in a page.
    const NOTHING = "data:,";
    const openly = root.HTMLCanvasElement?.prototype.getContext;
    const flat = (of, width, height) => {
        const canvas = document.createElement("canvas");
        canvas.width = width; canvas.height = height;
        const context = apply(openly, canvas, ["2d"]);
        context.drawImage(of, 0, 0, width, height);
        return context;
    };
    const picture = (of, width, height) => flat(of, width, height).canvas.toDataURL();
    const drawn = (canvas) => mute(() => canvas.toDataURL ? canvas.toDataURL() : picture(canvas, canvas.width, canvas.height), NOTHING);
    const image = (of) => mute(() => named(of) === "HTMLCanvasElement" ? of.toDataURL() : picture(of, of.videoWidth || of.naturalWidth || of.displayWidth || of.width?.baseVal?.value || of.width, of.videoHeight || of.naturalHeight || of.displayHeight || of.height?.baseVal?.value || of.height), NOTHING);

    // Of paths, blends and patterns the page keeps, how they were made: they cannot be asked for it.
    const paths = new WeakMap, blends = new WeakMap, patterns = new WeakMap;
    if (root.Path2D) {
        const Own = root.Path2D, proto = Own.prototype;
        const There = new Proxy(Own, {construct(own, given, as) {
            const path = Reflect.construct(own, given, as);
            if (!gone) mute(() => paths.set(path, given[0] === undefined ? new Outline : paths.has(given[0]) ? new Outline(paths.get(given[0])) : Outline.read(String(given[0]))));
            return path;
        }});
        root.Path2D = There;
        undo.push(() => { if (root.Path2D === There) root.Path2D = Own; });
        for (const name of PATHS)
            undo.push(hear(proto, name, (_, given, path) => paths.get(path)?.[name](...given)));
        undo.push(hear(proto, "addPath", (_, [other, m], path) => { const from = paths.get(other); if (from) paths.get(path)?.add(from, m && [m.a ?? m.m11 ?? 1, m.b ?? m.m12 ?? 0, m.c ?? m.m21 ?? 0, m.d ?? m.m22 ?? 1, m.e ?? m.m41 ?? 0, m.f ?? m.m42 ?? 0]); }));
    }
    // A canvas, as WebKit describes one.
    const size = ({width, height}) => ({width, height});
    const weight = (canvas) => canvas.width * canvas.height * 4;
    const describe = (it, context) => {
        const {canvas} = context, offscreen = !!root.OffscreenCanvas && canvas instanceof OffscreenCanvas, attributes = mute(() => context.getContextAttributes?.()) || undefined;
        return {
            canvasId: it.id, contextType: offscreen && !it.type.startsWith("offscreen-") ? `offscreen-${it.type}` : it.type, sizes: canvas ? [size(canvas)] : [], memoryCost: canvas ? weight(canvas) : 0,
            contextAttributes: attributes && Object.fromEntries(Object.entries(attributes).filter(([name, value]) => value !== undefined && value !== null && /^(alpha|colorSpace|desynchronized|willReadFrequently|depth|stencil|antialias|premultipliedAlpha|preserveDrawingBuffer|failIfMajorPerformanceCaveat|powerPreference)$/.test(name))),
        };
    };
    const program = (it, one) => {
        if (!one || programIds.has(one))
            return;
        const id = `program:${++last}`;
        programIds.set(one, id);
        programs.set(id, {it, one: new WeakRef(one), shaders: {}});
        ends.register(one, ["programDeleted", id], one);
        tell("programCreated", {programId: id, programType: "render", canvasId: it.id, sharesVertexFragmentShader: false});
    };
    const meet = (context, made) => {
        const type = TYPES[named(context)];
        if (!type || ids.has(context))
            return ids.get(context);
        const it = {id: `canvas:${++last}`, type, context: new WeakRef(context), undo: [], extensions: new Map, saved: made ? [] : undefined};
        ids.set(context, it);
        all.set(it.id, it);
        ends.register(context, ["canvasRemoved", it.id]);
        tell("canvasAdded", {...describe(it, context), stack: made});
        const {canvas} = context;
        if (canvas instanceof root.HTMLCanvasElement) {
            const sizes = new MutationObserver(() => { const now = it.context.deref()?.canvas; if (now) { tell("canvasSizeChanged", it.id, [size(now)]); tell("canvasMemoryChanged", it.id, weight(now)); } });
            sizes.observe(canvas, {attributes: true, attributeFilter: ["width", "height"]});
            it.undo.push(() => sizes.disconnect());
        }
        if (/2d$/.test(type)) {
            for (const [name, kind] of [["createLinearGradient", "linear-gradient"], ["createRadialGradient", "radial-gradient"], ["createConicGradient", "conic-gradient"]])
                it.undo.push(hear(context, name, (blend, given) => {
                    // WebKit tells the angle after the middle.
                    const points = kind === "conic-gradient" ? [given[1], given[2], given[0]] : given, made = {kind, points: points.map(Number), stops: []};
                    blends.set(blend, made);
                    it.undo.push(hear(blend, "addColorStop", (_, [at, color]) => made.stops.push([Number(at), String(color)])));
                }));
            it.undo.push(hear(context, "createPattern", (pattern, [of, repeat]) => { if (pattern) patterns.set(pattern, {of, repeat: repeat || "repeat"}); }));
        }
        if (/webgl/.test(type)) {
            it.undo.push(hear(context, "createProgram", (one) => program(it, one)));
            it.undo.push(hear(context, "deleteProgram", (_, [one]) => { const id = one && programIds.get(one); if (id && programs.delete(id)) { ends.unregister(one); tell("programDeleted", id); } }));
            it.undo.push(hear(context, "attachShader", (_, [one, shader]) => { const known = programs.get(programIds.get(one)); if (known) known.shaders[context.getShaderParameter(shader, context.SHADER_TYPE) === context.VERTEX_SHADER ? "vertex" : "fragment"] = shader; }));
            it.undo.push(hear(context, "getExtension", (extension, [name]) => { if (extension && !it.extensions.has(name)) { it.extensions.set(name, extension); tell("extensionEnabled", it.id, name); it.tracing?.follow(extension, name); } }));
        }
        if (made && auto && type !== "webgpu")
            record(it, {frames: auto, initiator: "auto-capture"});
        return it;
    };
    for (const Kind of [root.HTMLCanvasElement, root.OffscreenCanvas]) {
        const own = Kind?.prototype.getContext;
        if (!own)
            continue;
        const trap = {apply(own, that, given) {
            const context = apply(own, that, given);
            if (context && !gone && !ids.has(context)) mute(() => meet(context, stack(trap.apply)));
            return context;
        }}, there = new Proxy(own, trap);
        Kind.prototype.getContext = there;
        undo.push(() => { if (Kind.prototype.getContext === there) Kind.prototype.getContext = own; });
    }

    // What is done to a canvas, one thing after another, in WebKit's own writing of it.
    const record = (it, {frames: most, memory: room = 100 << 20, initiator}) => {
        const context = it.context.deref(), canvas = context.canvas, data = [], places = new Map, objects = new WeakMap, counts = {}, undone = [], gl = /webgl|bitmap/.test(it.type);
        let used = 0, seen = 0, first, frame, began = 0, inside = false;
        const keep = (value, key = value) => { if (!places.has(key)) { places.set(key, data.push(value) - 1); used += typeof value === "string" ? value.length : JSON.stringify(value).length; } return places.get(key); };
        const blend = ({kind, points, stops}) => keep([keep(kind), points, stops.map(([at, color]) => [at, keep(color)])], `blend ${JSON.stringify([kind, points, stops])}`);
        const pattern = ({of, repeat}) => { const text = image(of); return keep([keep(text), keep(repeat)], `pattern ${repeat} ${keep(text)}`); };
        const traced = (given) => { const frames = stack(given).map((f) => keep([keep(f[0]), keep(f[1]), f[2], f[3]], `frame ${f.join("\n")}`)); return keep([frames, false, false], `stack ${frames}`); };
        /// Things that cannot be sent are told by a number, in the order they were met.
        const reference = (of, kind) => { if (!objects.has(of)) objects.set(of, counts[kind] = (counts[kind] || 0) + 1); return [objects.get(of), kind]; };
        const argument = (value) => {
            switch (typeof value) {
            case "number": return [Number.isFinite(value) ? value : null, Swizzle.Number];
            case "bigint": return [Number(value), Swizzle.Number];
            case "boolean": return [value, Swizzle.Boolean];
            case "string": return [keep(value), Swizzle.String];
            case "undefined": case "function": case "symbol": return undefined;
            }
            if (value === null)
                return undefined;
            if (ArrayBuffer.isView(value) || value instanceof ArrayBuffer)
                return [0, Swizzle.TypedArray];
            if (Array.isArray(value))
                return [keep(JSON.stringify(value.map(argument).filter(Boolean))), Swizzle.ArrayOf];
            const kind = named(value);
            switch (kind) {
            case "HTMLImageElement": case "HTMLCanvasElement": case "HTMLVideoElement": case "OffscreenCanvas": case "CSSImageValue": case "VideoFrame": return [keep(image(value)), Swizzle.Image];
            case "ImageBitmap": return [keep(image(value)), Swizzle.ImageBitmap];
            case "ImageData": used += value.data.length * 4; return [data.push([[...value.data], value.width, value.height]) - 1, Swizzle.ImageData];
            case "CanvasGradient": return blends.has(value) ? [blend(blends.get(value)), Swizzle.CanvasGradient] : [keep(kind), Swizzle.None];
            case "CanvasPattern": return patterns.has(value) ? [pattern(patterns.get(value)), Swizzle.CanvasPattern] : [keep(kind), Swizzle.None];
            case "Path2D": return [keep(paths.get(value)?.text() || ""), Swizzle.Path2D];
            }
            if ("a" in value && "f" in value || kind.startsWith("DOMMatrix"))
                return [[value.a ?? 1, value.b ?? 0, value.c ?? 0, value.d ?? 1, value.e ?? 0, value.f ?? 0], Swizzle.DOMMatrix];
            if (Swizzle[kind])
                return reference(value, Swizzle[kind]);
            return [keep("Element"), Swizzle.None];
        };
        const start = () => {
            const attributes = mute(() => context.getContextAttributes?.()) || undefined;
            first = {attributes: size(canvas), parameters: attributes ? [attributes] : undefined, content: drawn(canvas)};
            if (!/2d$/.test(it.type))
                return;
            const {a, b, c, d, e, f} = context.getTransform(), state = {}, say = (name, value) => state[keep(name)] = value;
            say("setTransform", [a, b, c, d, e, f]);
            for (const name of ["globalAlpha", "lineWidth", "miterLimit", "shadowOffsetX", "shadowOffsetY", "shadowBlur", "lineDashOffset", "imageSmoothingEnabled"]) say(name, context[name]);
            for (const name of ["globalCompositeOperation", "lineCap", "lineJoin", "shadowColor", "font", "textAlign", "textBaseline", "direction", "imageSmoothingQuality"]) say(name, keep(context[name]));
            say("setLineDash", [context.getLineDash()]);
            for (const name of ["strokeStyle", "fillStyle"]) { const said = argument(context[name]); if (said && said[1] !== Swizzle.None) say(name, said[0]); }
            first.states = [state];
        };
        const done = (cut) => {
            if (!frame)
                return;
            const now = {actions: frame, duration: clock() - began, ...(cut ? {incomplete: true} : {})};
            frame = undefined;
            ++seen;
            tell("recordingProgress", it.id, [now], used);
            if (cut || used >= room || most && seen >= most)
                finish();
        };
        const finish = () => {
            if (it.tracing !== tracing)
                return;
            it.tracing = undefined;
            for (const put of undone.reverse()) mute(put);
            const type = it.type.replace(/^(offscreen-)?canvas-/, ""), offscreen = !!root.OffscreenCanvas && canvas instanceof OffscreenCanvas;
            tell("recordingFinished", it.id, first && {version: 3, type: `${offscreen ? "offscreen-" : ""}canvas-${type.replace(/^offscreen-/, "")}`, initialState: first, data});
        };
        /// One thing done, before it is: what it will change has to be seen as it was.
        const act = (name, given, above, receiver) => {
            if (!first) start();
            if (!frame) { frame = []; began = clock(); later(() => done(false)); }
            const said = given.map(argument).filter(Boolean), action = [keep(name), said.map((s) => s[0]), said.map((s) => s[1]), traced(above)];
            if (receiver) action.push(-1, receiver);
            frame.push(action);
            used += 40 + action[1].length * 8;
            return action;
        };
        const after = (action, name, answer) => {
            const kind = answer && typeof answer === "object" && Swizzle[named(answer)];
            if (kind && kind >= Swizzle.WebGLBuffer && kind !== Swizzle.ImageBitmap) action[4] = reference(answer, kind);
            if (gl && DRAWS.test(name)) { while (action.length < 6) action.push(-1); action.push(keep(drawn(canvas))); }
        };
        /// Every method and every value of `on`. What the page is in the middle of telling us of is not told twice.
        const follow = (on, extension) => {
            const receiver = extension && (Swizzle[named(on)] || Swizzle[extension.replace(/^(WEBGL|OES|EXT|ANGLE|KHR|NV|OVR)_/, (_, by) => by === "WEBGL" ? "WebGL" : by).replace(/_(\w)/g, (_, l) => l.toUpperCase())]);
            const names = new Set;
            for (let from = getPrototypeOf(on); from && from !== Object.prototype; from = getPrototypeOf(from))
                for (const name of ownKeys(from)) if (typeof name === "string" && name !== "constructor" && name !== "canvas") names.add(name);
            for (const name of names) {
                undone.push(place(on, name, (there) => {
                    const by = () => receiver ? reference(on, receiver) : undefined;
                    if (typeof there.value === "function") {
                        const trap = {apply(own, that, given) {
                            if (inside || that !== on) return apply(own, that, given);
                            inside = true;
                            let action;
                            try { action = mute(() => act(name, given, trap.apply, by())); } finally { inside = false; }
                            const answer = apply(own, that, given);
                            inside = true;
                            try { if (action) mute(() => after(action, name, answer)); } finally { inside = false; }
                            return answer;
                        }};
                        return {writable: true, value: new Proxy(there.value, trap)};
                    }
                    if (!there.get)
                        return there;
                    const get = function() { if (!inside) { inside = true; try { mute(() => act(name, [], get, by())); } finally { inside = false; } } return apply(there.get, on, []); };
                    const set = there.set && function(value) { if (!inside) { inside = true; try { mute(() => act(name, [value], set, by())); } finally { inside = false; } } apply(there.set, on, [value]); };
                    return {get, set};
                }));
            }
        };
        const tracing = it.tracing = {follow, stop() { frame ? done(true) : finish(); }};
        follow(context);
        for (const [name, extension] of it.extensions) follow(extension, name);
        for (const name of ["width", "height"])
            undone.push(place(canvas, name, (there) => { const set = function(value) { if (!inside) { inside = true; try { mute(() => act(name, [value], set, [0, Swizzle.Canvas])); } finally { inside = false; } } apply(there.set, canvas, [value]); }; return {get() { return apply(there.get, canvas, []); }, set}; }));
        tell("recordingStarted", it.id, initiator);
    };

    // Shaders: another text, none, or in another colour.
    const shader = ({it, one, shaders}, kind) => {
        const gl = it.context.deref(), type = kind === "vertex" ? gl.VERTEX_SHADER : gl.FRAGMENT_SHADER, all = gl.getAttachedShaders(one.deref()) || [];
        return all.find((s) => gl.getShaderParameter(s, gl.SHADER_TYPE) === type) || shaders[kind];
    };
    /// What has a program painted differently: around each draw of it.
    const paint = (it) => {
        const wanted = [...programs.values()].some((p) => p.it === it && (p.off || p.lit));
        if (!wanted) { for (const put of it.paints || []) put(); it.paints = undefined; return; }
        if (it.paints)
            return;
        const gl = it.context.deref();
        const around = (on, name) => place(on, name, ({value: own}) => ({writable: true, value: new Proxy(own, {apply(own, that, given) {
            const now = programs.get(programIds.get(gl.getParameter(gl.CURRENT_PROGRAM)));
            if (now?.off) return undefined;
            // Only what goes to the canvas itself.
            if (!now?.lit || gl.getParameter(gl.FRAMEBUFFER_BINDING)) return apply(own, that, given);
            const on = gl.isEnabled(gl.BLEND), color = gl.getParameter(gl.BLEND_COLOR), was = [gl.BLEND_EQUATION_RGB, gl.BLEND_EQUATION_ALPHA, gl.BLEND_SRC_RGB, gl.BLEND_DST_RGB, gl.BLEND_SRC_ALPHA, gl.BLEND_DST_ALPHA].map((p) => gl.getParameter(p));
            gl.enable(gl.BLEND); gl.blendColor(111 / 255, 168 / 255, 220 / 255, 2 / 3); gl.blendEquation(gl.FUNC_ADD); gl.blendFunc(gl.CONSTANT_COLOR, gl.ONE_MINUS_SRC_ALPHA);
            try { return apply(own, that, given); } finally {
                if (!on) gl.disable(gl.BLEND);
                gl.blendColor(...color); gl.blendEquationSeparate(was[0], was[1]); gl.blendFuncSeparate(was[2], was[3], was[4], was[5]);
            }
        }})}));
        it.paints = [gl, ...it.extensions.values()].flatMap((on) => { const names = []; for (let p = getPrototypeOf(on); p && p !== Object.prototype; p = getPrototypeOf(p)) names.push(...ownKeys(p).filter((n) => typeof n === "string" && /^(multiD|d)raw(Range)?(Arrays|Elements)/.test(n))); return names.map((n) => around(on, n)); });
    };
    /// Links again, and has the places the page keeps of the old one lead to the new one.
    const relink = (it, one, places) => {
        const gl = it.context.deref(), count = (what) => gl.getProgramParameter(one, what) || 0;
        for (let i = 0; i < count(gl.ACTIVE_ATTRIBUTES); ++i) { const {name} = gl.getActiveAttrib(one, i), at = gl.getAttribLocation(one, name); if (at >= 0) gl.bindAttribLocation(one, at, name); }
        const uniforms = () => { const all = []; for (let i = 0; i < count(gl.ACTIVE_UNIFORMS); ++i) { const {name, size, type} = gl.getActiveUniform(one, i); for (let n = 0; n < size; ++n) { const full = size > 1 ? name.replace(/\[0\]$/, `[${n}]`) : name, at = gl.getUniformLocation(one, full); if (at) all.push({name: full, type, at}); } } return all; };
        const using = gl.getParameter(gl.CURRENT_PROGRAM);
        gl.useProgram(one);
        const sets = (type) => { const T = {[gl.FLOAT]: "1fv", [gl.FLOAT_VEC2]: "2fv", [gl.FLOAT_VEC3]: "3fv", [gl.FLOAT_VEC4]: "4fv", [gl.INT_VEC2]: "2iv", [gl.INT_VEC3]: "3iv", [gl.INT_VEC4]: "4iv", [gl.BOOL_VEC2]: "2iv", [gl.BOOL_VEC3]: "3iv", [gl.BOOL_VEC4]: "4iv", [gl.FLOAT_MAT2]: "M2", [gl.FLOAT_MAT3]: "M3", [gl.FLOAT_MAT4]: "M4", 0x8dc6: "2uiv", 0x8dc7: "3uiv", 0x8dc8: "4uiv", 0x1405: "1uiv", 0x8b65: "M2x3", 0x8b66: "M2x4", 0x8b67: "M3x2", 0x8b68: "M3x4", 0x8b69: "M4x2", 0x8b6a: "M4x3"}[type] || "1iv"; return T[0] === "M" ? (at, v) => gl[`uniformMatrix${T.slice(1)}fv`](at, false, v) : (at, v) => gl[`uniform${T}`](at, v); };
        const list = (value) => typeof value === "object" ? [...value].map(Number) : [Number(value)], before = uniforms().map((u) => ({...u, value: list(gl.getUniform(one, u.at))}));
        // Which of the places kept is which: each is given a number, a bit at a time, and asked for it.
        const bits = Math.ceil(Math.log2(before.length + 1)), numbers = new Map(places.map((p) => [p, 0]));
        for (let bit = 0; bit < bits; ++bit) {
            before.forEach((u, i) => sets(u.type)(u.at, u.value.map(() => (i + 1) >> bit & 1)));
            for (const p of places) { const now = mute(() => gl.getUniform(one, p)); if (now === null || now === undefined) numbers.delete(p); else if (numbers.has(p) && list(now)[0]) numbers.set(p, numbers.get(p) | 1 << bit); }
        }
        while (gl.getError()) {}
        gl.linkProgram(one);
        const linked = gl.getProgramParameter(one, gl.LINK_STATUS), fresh = linked ? new Map(uniforms().map((u) => [u.name, u])) : new Map;
        if (linked) {
            gl.useProgram(one);
            for (const u of before) { const now = fresh.get(u.name); if (now?.type === u.type) sets(u.type)(now.at, u.value); }
        }
        gl.useProgram(using);
        while (gl.getError()) {}
        it.moved ||= new WeakMap;
        for (const [p, n] of numbers) if (n) it.moved.set(p, fresh.get(before[n - 1].name)?.at || null);
        if (!it.leads) {
            it.leads = true;
            for (const name of ownKeys(getPrototypeOf(gl)).filter((n) => typeof n === "string" && /^uniform(\d|Matrix)|^getUniform$/.test(n)))
                it.undo.push(place(gl, name, ({value: own}) => ({writable: true, value: new Proxy(own, {apply(own, that, given) { const at = name === "getUniform" ? 1 : 0; if (it.moved.has(given[at])) given[at] = it.moved.get(given[at]); return apply(own, that, given); }})})));
        }
        return linked;
    };

    const of = (id) => { const context = all.get(id)?.context.deref(); if (!context) throw new Error("Missing canvas for given canvasId"); return context; };
    const known = (id) => { const it = programs.get(id); if (!it?.one.deref() || !it.it.context.deref()) throw new Error("Missing program for given programId"); return it; };
    const leave = () => {
        if (gone)
            return;
        for (const it of all.values()) it.tracing?.stop();
        for (const p of programs.values()) p.off = p.lit = false;
        gone = true;
        for (const it of all.values()) { if (it.context.deref()) mute(() => paint(it)); for (const put of it.undo.reverse()) mute(put); }
        for (const put of undo.reverse()) mute(put);
        root.removeEventListener(KEY, leave);
        wake?.();
    };
    root.addEventListener(KEY, leave);

    return {
        leave,
        /// Those that were there before us, all together.
        meet(contexts) { for (const context of contexts) meet(context); },
        programs(list) { for (const one of list) if (named(one) === "WebGLProgram") for (const it of all.values()) { const gl = it.context.deref(); if (/webgl/.test(it.type) && gl && gl.isProgram(one)) program(it, one); } },
        /// What happened since it was last asked, when there is something; nothing once it left.
        async next() {
            if (!news.length && !gone) await new Promise((r) => wake = r);
            wake = undefined;
            return news.length ? JSON.stringify(news.splice(0)) : gone ? null : "[]";
        },
        set auto(count) { auto = count; },
        context: of,
        canvas: (id) => { const {canvas} = of(id); return canvas?.isConnected ? canvas : null; },
        async content(id) {
            const context = of(id), {canvas} = context;
            // What a canvas was drawn with is thrown away once shown, unless it was asked to be kept: it is taken in time.
            if (/webgl|webgpu/.test(all.get(id).type) && !context.getContextAttributes?.()?.preserveDrawingBuffer)
                await new Promise((r) => { root.requestAnimationFrame?.(r); root.setTimeout(r, 300); });
            const said = drawn(canvas), empty = said === NOTHING || /webgl|webgpu/.test(all.get(id).type) && mute(() => !flat(canvas, 16, 16).getImageData(0, 0, 16, 16).data.some(Boolean), true);
            return JSON.stringify({content: said, empty});
        },
        record(id, frames, memory) { const it = all.get(id); of(id); if (it.type === "webgpu") throw new Error("Not supported"); if (it.tracing) throw new Error("Already recording canvas"); record(it, {frames, memory, initiator: "frontend"}); },
        stop(id) { of(id); const it = all.get(id); if (!it.tracing) throw new Error("Not recording canvas"); it.tracing.stop(); },
        source(id, kind) { const it = known(id), found = shader(it, kind); if (!found) throw new Error("Missing shader of given shaderType for given programId"); return it.it.context.deref().getShaderSource(found); },
        update(id, kind, source, places) {
            const it = known(id), gl = it.it.context.deref(), found = shader(it, kind);
            if (!found) throw new Error("Failed to update shader of given shaderType for given programId");
            const was = gl.getShaderSource(found);
            gl.shaderSource(found, source);
            gl.compileShader(found);
            if (!gl.getShaderParameter(found, gl.COMPILE_STATUS)) { const errors = gl.getShaderInfoLog(found) || ""; return errors; }
            if (!relink(it.it, it.one.deref(), places)) { const errors = gl.getProgramInfoLog(it.one.deref()) || "";  gl.shaderSource(found, was); gl.compileShader(found); relink(it.it, it.one.deref(), places); return errors; }
            return "";
        },
        paint(id, what, on) { const it = known(id); it[what] = on; paint(it.it); },
    };
};
