// The canvases of a page and what is drawn on them, told by the one of ours who stands by them (`Mako.easel`).
"use strict";
(() => {
    const {send, on} = Mako.cdp, say = Mako.say, add = (name, run) => Mako.commands[name] = run;
    const KEY = "mako-easel", GROUP = "mako-easel", KINDS = ["CanvasRenderingContext2D", "OffscreenCanvasRenderingContext2D", "ImageBitmapRenderingContext", "WebGLRenderingContext", "WebGL2RenderingContext", "GPUCanvasContext"];
    // The page's own worlds, one a frame; and in each, while the tab is open, ours.
    const worlds = new Map, easels = new Map;
    let open = false, auto = 0, script;
    const made = (after) => `(() => { const easel = (${Mako.easel})({Swizzle: ${JSON.stringify(WI.Recording.Swizzle)}, outline: ${Mako.outline}, PATHS: ${JSON.stringify(Mako.PATHS)}, auto: ${auto}, KEY: ${JSON.stringify(KEY)}}); ${after} })()`;

    /// Asks the one of `world` to do `what`.
    const ask = async (world, what, args = [], {objectGroup, byValue = true, awaitPromise = true} = {}) => {
        const objectId = easels.get(world);
        if (!objectId)
            throw new Error("Missing canvas for given canvasId");
        const {result, exceptionDetails} = await send("Runtime.callFunctionOn", {objectId, functionDeclaration: `function(what, ...given) { return this[what](...given); }`, arguments: [{value: what}, ...args.map((a) => a?.objectId ? {objectId: a.objectId} : {value: a})], awaitPromise, silent: true, ...(byValue ? {returnByValue: true} : {objectGroup})});
        if (exceptionDetails)
            throw new Error(exceptionDetails.exception?.description?.split("\n")[0].replace(/^Error: /, "") || exceptionDetails.text);
        return byValue ? result.value : result;
    };
    // Names are the page's own, and there may be several of them.
    const outer = (world, id) => `${world}:${id}`, inner = (id) => { const cut = id.indexOf(":"); return [Number(id.slice(0, cut)), id.slice(cut + 1)]; };
    const tell = (world, [what, first, ...rest]) => {
        const id = (of) => outer(world, of);
        switch (what) {
        case "canvasAdded": {
            const {stack, ...canvas} = first;
            return say("Canvas.canvasAdded", {canvas: {...canvas, canvasId: id(canvas.canvasId), stackTrace: stack?.length ? {callFrames: stack.map(([functionName, url, lineNumber, columnNumber]) => ({functionName, url, scriptId: "", lineNumber, columnNumber: Math.max(0, columnNumber - 1)}))} : undefined}});
        }
        case "canvasRemoved": return say("Canvas.canvasRemoved", {canvasId: id(first)});
        case "canvasSizeChanged": return say("Canvas.canvasSizeChanged", {canvasId: id(first), sizes: rest[0]});
        case "canvasMemoryChanged": return say("Canvas.canvasMemoryChanged", {canvasId: id(first), memoryCost: rest[0]});
        case "extensionEnabled": return say("Canvas.extensionEnabled", {canvasId: id(first), extension: rest[0]});
        case "programCreated": return say("Canvas.programCreated", {shaderProgram: {...first, programId: id(first.programId), canvasId: id(first.canvasId)}});
        case "programDeleted": return say("Canvas.programDeleted", {programId: id(first)});
        case "recordingStarted": Mako.follow(); return say("Canvas.recordingStarted", {canvasId: id(first), initiator: rest[0]});
        case "recordingProgress": return say("Canvas.recordingProgress", {canvasId: id(first), frames: rest[0], bufferUsed: rest[1]});
        case "recordingFinished": return say("Canvas.recordingFinished", {canvasId: id(first), recording: rest[0] || undefined});
        }
    };
    const listen = async (world) => {
        try {
            for (let news; open && easels.has(world) && (news = await ask(world, "next")) !== null;)
                for (const one of JSON.parse(news || "[]")) tell(world, one);
        } catch {
            // The page went elsewhere, with all it had.
        }
        easels.delete(world);
    };
    /// All there are of a kind: only the engine can tell of those made before. The page stands still
    /// meanwhile, for as long as all its memory takes to be gone through.
    const every = async (world, kind) => {
        const {result: proto} = await send("Runtime.evaluate", {contextId: world, expression: `globalThis.${kind}?.prototype`, objectGroup: GROUP, silent: true});
        return proto.objectId ? (await send("Runtime.queryObjects", {prototypeObjectId: proto.objectId, objectGroup: GROUP})).objects : null;
    };
    /// What the page draws with, of every kind, looked for once and not once for each: for as long as it
    /// takes, all the kinds come from one thing of ours. A page that keeps them as they are has them
    /// looked for one by one.
    const drawn = async (world) => {
        const {result: kinds} = await send("Runtime.evaluate", {contextId: world, objectGroup: GROUP, silent: true, expression: `(() => {
            const top = Object.prototype, of = Object.getPrototypeOf, stem = {}, moved = new Set, kinds = ${JSON.stringify([...KINDS, "WebGLProgram"])}, models = new Set;
            for (const kind of kinds) {
                let one = globalThis[kind]?.prototype;
                models.add(one);
                while (one && of(one) && of(one) !== top) one = of(one);
                if (one && !moved.has(one)) { if (!Reflect.setPrototypeOf(one, stem)) { back(); return null; } moved.add(one); }
            }
            function back() { for (const one of moved) Reflect.setPrototypeOf(one, top); }
            const pick = (all) => all.filter((one) => !models.has(one) && kinds.includes(top.toString.call(one).slice(8, -1)));
            return {stem, back, pick};
        })()`});
        if (!kinds.objectId)
            return null;
        const call = (functionDeclaration, args = [], byValue = true) => send("Runtime.callFunctionOn", {objectId: kinds.objectId, functionDeclaration, arguments: args, returnByValue: byValue, objectGroup: GROUP, silent: true}).then((r) => r.result);
        try {
            const stem = await call("function() { return this.stem; }", [], false);
            const {objects} = await send("Runtime.queryObjects", {prototypeObjectId: stem.objectId, objectGroup: GROUP});
            return await call("function(all) { return this.pick(all); }", [{objectId: objects.objectId}], false);
        } finally {
            await call("function() { this.back(); }");
        }
    };
    const visit = async (world) => {
        if (easels.has(world))
            return;
        easels.set(world, null);
        try {
            // One that was put there before the page's own scripts has seen it all.
            const waiting = await send("Runtime.evaluate", {contextId: world, expression: `(() => { const key = Symbol.for(${JSON.stringify(KEY)}), easel = globalThis[key]; delete globalThis[key]; return easel; })()`, silent: true});
            if (waiting.result.objectId) {
                easels.set(world, waiting.result.objectId);
                return void listen(world);
            }
            const {result} = await send("Runtime.evaluate", {contextId: world, expression: made("return easel;"), silent: true});
            if (!result.objectId || !open)
                return void easels.delete(world);
            easels.set(world, result.objectId);
            listen(world);
            const all = await drawn(world);
            if (all) {
                await ask(world, "meet", [all]);
                await ask(world, "programs", [all]);
                return;
            }
            for (const kind of [...KINDS, "WebGLProgram"]) {
                const list = await every(world, kind);
                if (list) await ask(world, kind === "WebGLProgram" ? "programs" : "meet", [list]);
            }
        } catch {
            easels.delete(world);
        } finally {
            send("Runtime.releaseObjectGroup", {objectGroup: GROUP}).catch(() => {});
        }
    };
    on("Runtime.executionContextCreated", ({context: {id, auxData}}) => { if (auxData?.isDefault) { worlds.set(id, auxData.frameId); if (open) visit(id); } });
    const lost = (world) => { worlds.delete(world); easels.delete(world); };
    on("Runtime.executionContextDestroyed", ({executionContextId}) => lost(executionContextId));
    on("Runtime.executionContextsCleared", () => { for (const world of [...worlds.keys()]) lost(world); });

    /// Has one stand in each page from its first moment on, or no more.
    let turn = Promise.resolve(), wanted = false, looked = false;
    const station = () => turn = turn.then(async () => {
        const was = script;
        script = open ? (await send("Page.addScriptToEvaluateOnNewDocument", {source: made(`Object.defineProperty(globalThis, Symbol.for(${JSON.stringify(KEY)}), {value: easel, configurable: true});`)})).identifier : undefined;
        if (was)
            await send("Page.removeScriptToEvaluateOnNewDocument", {identifier: was});
    }).catch((e) => console.error(e));
    // One frame after the other, and the page goes on in between: together they would keep it still from the
    // first to the last. Those that show a canvas come first.
    const RESTS = 3;
    const begin = async () => {
        if (open || !wanted || !looked)
            return;
        open = true;
        station();
        const shows = async (world) => [world, (await send("Runtime.evaluate", {contextId: world, expression: "document.getElementsByTagName('canvas').length", returnByValue: true, silent: true}).catch(() => null))?.result.value || 0];
        for (const [world] of (await Promise.all([...worlds.keys()].map(shows))).sort(([, a], [, b]) => b - a)) {
            if (!open || !worlds.has(world)) continue;
            const since = performance.now();
            await visit(world);
            await new Promise((r) => setTimeout(r, (performance.now() - since) * RESTS));
        }
    };
    /// Somebody looks at the Graphics tab: until then nothing is looked for in the page. The interface
    /// asks for it as soon as it is there, whichever tab it shows.
    Mako.canvases = () => { looked = true; begin(); };
    add("Canvas.enable", () => { wanted = true; begin(); });
    add("Canvas.disable", async () => {
        wanted = false;
        if (!open)
            return;
        open = false;
        station();
        await Promise.all([...easels.keys()].map((world) => ask(world, "leave").catch(() => {})));
        easels.clear();
    });
    add("Canvas.setRecordingAutoCaptureFrameCount", async ({count}) => {
        auto = count;
        if (!open)
            return;
        await station();
        await Promise.all([...easels.values()].filter(Boolean).map((objectId) => send("Runtime.callFunctionOn", {objectId, functionDeclaration: "function(count) { this.auto = count; }", arguments: [{value: count}]}).catch(() => {})));
    });

    const one = (canvasId, what, ...args) => { const [world, id] = inner(canvasId); return ask(world, what, [id, ...args]); };
    /// The canvas itself, when it is somewhere in the page.
    const element = async (canvasId) => { const [world, id] = inner(canvasId); return (await ask(world, "canvas", [id], {byValue: false, objectGroup: GROUP + "-element"})).objectId; };
    add("Canvas.requestNodes", async ({canvasId}) => {
        // One made while its page loads is asked for before the interface has the new document: a node it does not
        // know has no name.
        for (let tries = 0; tries < 20; ++tries) {
            await WI.domManager.requestDocument().catch(() => {});
            const objectId = await element(canvasId);
            if (!objectId)
                break;
            const {nodeId} = await send("DOM.requestNode", {objectId}).catch(() => ({}));
            if (nodeId && WI.domManager.nodeForId(nodeId))
                return {nodeIds: [nodeId]};
            await new Promise((r) => setTimeout(r, 100));
        }
        return {nodeIds: []};
    });
    add("Canvas.requestCSSCanvasClientNodes", () => ({clientNodeIds: []}));
    add("Canvas.requestContent", async ({canvasId}) => {
        const {content, empty} = JSON.parse(await one(canvasId, "content"));
        if (!empty)
            return {content};
        // What the page may not read, or has thrown away: as it is seen.
        const objectId = await element(canvasId), {model} = objectId ? await send("DOM.getBoxModel", {objectId}).catch(() => ({})) : {};
        if (!model?.width)
            return {content};
        const {cssVisualViewport: v} = await send("Page.getLayoutMetrics"), [x, y, , , right, bottom] = model.content;
        const shot = await send("Page.captureScreenshot", {format: "png", clip: {x: x + v.pageX, y: y + v.pageY, width: right - x, height: bottom - y, scale: 1}, captureBeyondViewport: false}).catch(() => null);
        return {content: shot ? "data:image/png;base64," + shot.data : content};
    });
    add("Canvas.resolveContext", async ({canvasId, objectGroup}) => { const [world, id] = inner(canvasId); return {object: Mako.value(await ask(world, "context", [id], {byValue: false, objectGroup}))}; });
    add("Canvas.startRecording", async ({canvasId, frameCount, memoryLimit}) => { await one(canvasId, "record", frameCount || 0, memoryLimit || 100 << 20); });
    add("Canvas.stopRecording", async ({canvasId}) => { await one(canvasId, "stop"); });
    add("Canvas.requestShaderSource", async ({programId, shaderType}) => ({source: await one(programId, "source", shaderType)}));
    add("Canvas.updateShader", async ({programId, shaderType, source}) => {
        const [world] = inner(programId), places = await every(world, "WebGLUniformLocation");
        try {
            const errors = await one(programId, "update", shaderType, source, places);
            for (const error of errors.split("\n").filter((e) => e.trim().replace(/\0/g, "")))
                say("Console.messageAdded", {message: {source: "rendering", level: "error", type: "log", text: `WebGL: ${error}`, timestamp: Date.now() / 1000}});
        } finally {
            send("Runtime.releaseObjectGroup", {objectGroup: GROUP}).catch(() => {});
        }
    });
    add("Canvas.setShaderProgramDisabled", async ({programId, disabled}) => { await one(programId, "paint", "off", disabled); });
    add("Canvas.setShaderProgramHighlighted", async ({programId, highlighted}) => { await one(programId, "paint", "lit", highlighted); });
})();
