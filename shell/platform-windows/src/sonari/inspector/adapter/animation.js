// The animations of a page: those of its styles, and those its scripts make.
"use strict";
Mako.moves = (() => {
    const {send, on} = Mako.cdp, say = Mako.say, add = (name, run) => Mako.commands[name] = run;
    // Known by the engine's name of each; which are told to whom: the Graphics tab, and a recording.
    const known = new Map, listed = new Set, ends = new Map;
    let listing = false, recording = false, enabled = false, wanted = false, looked = false;
    const wake = async () => {
        if (enabled)
            return;
        enabled = true;
        await send("Animation.enable");
    };
    const sleep = () => {
        if (listing || recording || !enabled)
            return;
        enabled = false;
        known.clear();
        for (const timer of ends.values()) clearTimeout(timer);
        ends.clear();
        send("Animation.disable").catch(() => {});
    };
    const named = ({name, type}) => type === "CSSTransition" ? {cssTransitionProperty: name} : type === "CSSAnimation" ? {cssAnimationName: name} : name ? {name} : {};
    const node = async (a) => (await send("DOM.pushNodesByBackendIdsToFrontend", {backendNodeIds: [a.source.backendNodeId]}).catch(() => ({nodeIds: []}))).nodeIds[0];
    /// In a recording only what a style began has a line, as in WebKit.
    const track = async (a, animationState, timestamp) => {
        if (!recording || !/^CSS/.test(a.type) || !a.source?.backendNodeId)
            return;
        const nodeId = await node(a);
        if (nodeId)
            say("Animation.trackingUpdate", {timestamp: timestamp || await Mako.recorder.now(), event: {trackingAnimationId: a.id, animationState, nodeId, ...(a.type === "CSSTransition" ? {transitionProperty: a.name} : {animationName: a.name})}});
    };
    const list = (a) => {
        if (!listing || listed.has(a.id))
            return;
        listed.add(a.id);
        say("Animation.animationCreated", {animation: {animationId: a.id, ...named(a)}});
    };
    const forget = (id) => {
        clearTimeout(ends.get(id));
        ends.delete(id);
        known.delete(id);
        if (listed.delete(id))
            say("Animation.animationDestroyed", {animationId: id});
    };
    const goes = (a) => {
        const fresh = !known.has(a.id), changed = !fresh && JSON.stringify(known.get(a.id).source) !== JSON.stringify(a.source);
        known.set(a.id, a);
        list(a);
        if (changed && listed.has(a.id))
            say("Animation.effectChanged", {animationId: a.id});
        const {delay = 0, endDelay = 0, duration = 0, iterations} = a.source || {};
        track(a, delay > 0 ? "delayed" : "active");
        clearTimeout(ends.get(a.id));
        // The engine tells of a start and of a break, never of an end.
        const whole = iterations === null || iterations === undefined || a.playbackRate === 0 ? Infinity : (delay + duration * iterations + endDelay) / Math.abs(a.playbackRate || 1);
        if (delay > 0)
            setTimeout(() => known.get(a.id) === a && track(a, "active"), delay / Math.abs(a.playbackRate || 1));
        if (whole < 2 ** 31)
            ends.set(a.id, setTimeout(() => {
                track(a, "done");
                if (!/^(forwards|both)$/.test(a.source?.fill))
                    forget(a.id);
            }, whole + 50));
    };
    on("Animation.animationStarted", ({animation}) => goes(animation));
    on("Animation.animationUpdated", ({animation}) => known.has(animation.id) && animation.playState === "running" ? goes(animation) : known.set(animation.id, animation));
    on("Animation.animationCanceled", async ({id}) => {
        const a = known.get(id);
        if (a)
            await track(a, "canceled");
        forget(id);
    });
    on("Page.frameNavigated", ({frame}) => { if (!frame.parentId) for (const id of [...known.keys()]) forget(id); });

    const one = (id) => {
        const a = known.get(id);
        if (!a)
            throw new Error("Missing animation for given animationId");
        return a;
    };
    const begin = async () => {
        if (listing || !wanted || !looked)
            return;
        listing = true;
        await wake();
        for (const a of known.values()) list(a);
    };
    add("Animation.enable", () => { wanted = true; begin(); });
    add("Animation.disable", () => { wanted = listing = false; listed.clear(); sleep(); });
    add("Animation.requestEffect", async ({animationId}) => {
        const {source: s} = one(animationId);
        if (!s)
            return {};
        const {object} = await Mako.commands["Animation.resolveAnimation"]({animationId, objectGroup: "mako-moves"}).catch(() => ({}));
        // Its steps as they are now, which the engine tells of a style's own but not of a script's.
        const {result} = object ? await send("Runtime.callFunctionOn", {objectId: object.objectId, returnByValue: true, silent: true, functionDeclaration: `function() {
            const {effect} = this, t = effect?.getTiming?.() || {};
            return {easing: t.easing, fill: t.fill, frames: (effect?.getKeyframes?.() || []).map(({offset, computedOffset, easing, composite, ...style}) => ({offset: computedOffset ?? offset ?? 0, easing, style: Object.entries(style).map(([name, value]) => name.replace(/[A-Z]/g, (l) => "-" + l.toLowerCase()).replace(/^css-(offset|float)$/, "$1") + ": " + value + ";").join(" ")}))};
        }`}) : {result: {}};
        send("Runtime.releaseObjectGroup", {objectGroup: "mako-moves"}).catch(() => {});
        const is = result.value || {};
        return {effect: {
            startDelay: s.delay, endDelay: s.endDelay, iterationCount: s.iterations === null || s.iterations === undefined ? -1 : s.iterations, iterationStart: s.iterationStart, iterationDuration: s.duration,
            timingFunction: is.easing || s.easing, playbackDirection: s.direction, fillMode: s.fill, keyframes: is.frames?.length ? is.frames : (s.keyframesRule?.keyframes || []).map((k) => ({offset: parseFloat(k.offset) / 100, easing: k.easing})),
        }};
    });
    add("Animation.requestEffectTarget", async ({animationId}) => {
        const nodeId = await node(one(animationId));
        if (!nodeId)
            throw new Error("Missing target for given animationId");
        const of = WI.domManager.nodeForId(nodeId);
        return {effectTarget: of?.isPseudoElement() ? {nodeId: of.parentNode.id, pseudoId: of.pseudoType()} : {nodeId}};
    });
    add("Animation.resolveAnimation", async ({animationId, objectGroup}) => {
        const {remoteObject} = await send("Animation.resolveAnimation", {animationId});
        const {result} = await send("Runtime.callFunctionOn", {objectId: remoteObject.objectId, functionDeclaration: "function(){return this}", objectGroup, silent: true});
        return {object: Mako.value(result)};
    });
    return {
        watch: async () => { recording = true; await wake(); },
        rest: () => { recording = false; sleep(); },
        /// Somebody looks at them, in the Graphics tab: until then the page is not asked to tell of any.
        look: () => { looked = true; begin(); },
    };
})();
