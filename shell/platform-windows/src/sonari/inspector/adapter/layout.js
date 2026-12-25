// What each element is in the layout: the marks beside it in the tree (flex, grid, scroll, event),
// and which ones are not drawn at all. Safari is told of all this for free; here the page is asked,
// so only what is on the inspector's own screen is asked for, all of it at once. It costs the same
// on any page, however large it is and however much it moves.
"use strict";
Mako.layout = (() => {
    const {send, on} = Mako.cdp, say = Mako.say, add = (name, run) => Mako.commands[name] = run;
    const GROUP = "mako-flags", SOON = 40, REST = 120, WIDE = 2000, AHEAD = 24, SLICE = 200;
    /// The page works for this at most one part in so many of its time.
    const SHARE = 20, EACH = 0.4;
    /// The engine's handle of each one asked about, and of what tells who hears events, by document.
    const held = new Map, hears = new Map;
    /// The frame each document of a frame is in, and whose `style` changed since it was last read.
    const frames = new Map, touched = new Set;
    let timer = 0, due = 0, busy = false, again = false, last = 0, cost = 0;

    const LOOK = `function(hears, read, ...elements) {
        const began = performance.now();
        const flags = elements.map((e) => {
            const flags = [], s = getComputedStyle(e), box = e.checkVisibility(), d = s.display;
            if (box) flags.push("rendered");
            if (box && /auto|scroll/.test(s.overflow) && (e.scrollHeight > e.clientHeight || e.scrollWidth > e.clientWidth)) flags.push("scrollable");
            if (box && /flex$/.test(d)) flags.push("flex");
            if (box && /grid$/.test(d)) flags.push(/subgrid/.test(s.gridTemplateColumns + s.gridTemplateRows) ? "subgrid" : "grid");
            if (e.assignedSlot) flags.push("slot-assigned");
            if (e.localName === "slot" && e.assignedNodes().length) flags.push("slot-filled");
            if (hears && Object.keys(hears(e)).some((type) => !type.startsWith("mako-"))) flags.push("event");
            return flags;
        });
        return {flags, styles: read.map((n) => elements[n].getAttribute("style")), ms: performance.now() - began};
    }`;

    /// The elements whose rows are on the screen, or about to be, and the one that is chosen.
    const seen = () => {
        const view = WI.tabBrowser?.selectedTabContentView?.contentBrowser?.currentContentView, nodes = new Map;
        if (!(view instanceof WI.DOMTreeContentView) || !view.isAttached)
            return [];
        const take = (node) => { if (node?.nodeType?.() === Node.ELEMENT_NODE && !node.destroyed) nodes.set(node.id, node); };
        const {left, top, width, height} = view.element.getBoundingClientRect(), tree = view.domTreeOutline;
        let first;
        for (let y = top + 2; !first && y < top + height; y += 20)
            first = tree.treeElementFromPoint(left + width / 2, y);
        first ||= tree.children[0];
        for (let row = first, n = 0; row && n < AHEAD; row = row.traversePreviousTreeElement(true, true), ++n)
            take(row.representedObject);
        for (let row = first, n = height / 14 + AHEAD; row && n > 0; row = row.traverseNextTreeElement(true, null, true), --n)
            take(row.representedObject);
        take(WI.domManager.inspectedNode);
        return [...nodes.values()];
    };
    const letGo = () => { held.clear(); hears.clear(); send("Runtime.releaseObjectGroup", {objectGroup: GROUP}).catch(() => {}); };
    const told = (node, flags) => { if (flags.join() !== node.layoutFlags.join()) say("CSS.nodeLayoutFlagsChanged", {nodeId: node.id, layoutFlags: flags}); };

    /// Asks the page about `nodes`, those of a document together, and tells what is otherwise.
    const ask = async (nodes) => {
        if (held.size > SLICE * 5)
            letGo();
        const fresh = nodes.filter((n) => !held.has(n.id));
        await Promise.all(fresh.map((n) => send("DOM.resolveNode", {nodeId: n.id, objectGroup: GROUP}).then(({object}) => held.set(n.id, object.objectId), () => {})));
        // Each of these was a question of its own.
        let spent = fresh.length * EACH;
        for (const [page, all] of Map.groupBy(nodes.filter((n) => held.has(n.id)), (n) => n.ownerDocument?.id)) {
            const frame = frames.get(page), world = frame && Mako.world(frame);
            if (!hears.has(page) && (!frame || world))
                hears.set(page, (await send("Runtime.evaluate", {expression: "getEventListeners", includeCommandLineAPI: true, contextId: world, objectGroup: GROUP, silent: true})).result.objectId);
            const read = all.flatMap((n, i) => touched.delete(n.id) ? [i] : []), hear = hears.get(page);
            const {result: {value}} = await send("Runtime.callFunctionOn", {objectId: held.get(all[0].id), functionDeclaration: LOOK, returnByValue: true, silent: true,
                arguments: [hear ? {objectId: hear} : {value: null}, {value: read}, ...all.map((n) => ({objectId: held.get(n.id)}))]});
            spent += value.ms;
            all.forEach((n, i) => { if (!n.destroyed) told(n, value.flags[i]); });
            read.forEach((i, n) => {
                if (!all[i].destroyed && value.styles[n] !== null && value.styles[n] !== all[i].getAttribute("style"))
                    say("DOM.attributeModified", {nodeId: all[i].id, name: "style", value: value.styles[n]});
            });
        }
        return spent;
    };
    const look = async () => {
        timer = 0;
        if (busy || document.hidden || Mako.nudged())
            return void (again = true);
        busy = true;
        again = false;
        try {
            const nodes = seen();
            if (nodes.length)
                cost = await ask(nodes);
        } catch {
            // One of them went meanwhile, with its page or by itself.
            letGo();
        }
        last = performance.now();
        busy = false;
        if (again)
            plan(REST);
    };
    const plan = (rest) => {
        const when = Math.max(performance.now() + rest, last + cost * SHARE);
        if (timer && due <= when)
            return;
        clearTimeout(timer);
        due = when;
        timer = setTimeout(look, when - performance.now());
    };

    // The Layout panel has them all, wherever they are: while it is on the screen, the engine is asked
    // which there are. It answers at once, and names only those.
    const SHOWS = {flex: ["flex", "inline-flex"], grid: ["grid", "inline-grid"]};
    let whole = false, root = 0, boxes = new Map, soonest = 0, waits = 0, counting = false;
    const wide = () => { if (whole && root && !counting && !waits) waits = setTimeout(everywhere, Math.max(0, soonest - performance.now())); };
    const everywhere = async () => {
        waits = 0;
        counting = true;
        let rest = WIDE;
        const began = performance.now(), found = new Map, of = root;
        try {
            for (const [kind, values] of Object.entries(SHOWS)) {
                const {nodeIds} = await send("DOM.getNodesForSubtreeByStyle", {nodeId: of, computedStyles: values.map((value) => ({name: "display", value})), pierce: true});
                for (const id of nodeIds) found.set(id, kind);
            }
            rest = Math.max(WIDE, (performance.now() - began) * SHARE);
            const grids = [];
            for (const [id] of boxes)
                if (!found.has(id)) { const node = WI.domManager.nodeForId(id); node && told(node, node.layoutFlags.filter((f) => !/grid|flex/.test(f))); }
            let n = 0;
            for (const [id, kind] of found) {
                if (boxes.get(id) === kind)
                    continue;
                const node = WI.domManager.nodeForId(id);
                if (!node)
                    continue;
                if (kind === "grid" && grids.length < SLICE) grids.push(node);
                else told(node, ["rendered", kind, ...node.layoutFlags.filter((f) => !/grid|flex|rendered/.test(f))]);
                // The interface has to draw each: it is let breathe between them.
                if (++n % SLICE === 0) await new Promise((r) => setTimeout(r, 30));
                if (!whole || of !== root) break;
            }
            // What is a grid inside another takes a closer look.
            if (grids.length) await ask(grids);
            boxes = found;
        } catch {
            // The page went.
        }
        counting = false;
        soonest = performance.now() + rest;
        if (of !== root)
            wide();
    };

    const moved = () => { plan(REST); wide(); };
    for (const event of ["DOM.attributeModified", "DOM.attributeRemoved", "DOM.childNodeInserted", "DOM.childNodeRemoved", "DOM.childNodeCountUpdated", "CSS.styleSheetChanged", "CSS.styleSheetAdded", "CSS.styleSheetRemoved", "CSS.mediaQueryResultChanged", "Page.loadEventFired", "Page.frameResized"])
        on(event, moved);
    // Whatever is done in the inspector may put others on its screen.
    for (const event of ["scroll", "click", "keydown", "pointerup"])
        document.addEventListener?.(event, () => plan(SOON), {capture: true, passive: true});
    document.addEventListener?.("visibilitychange", () => { if (!document.hidden && again) plan(SOON); });

    add("CSS.setLayoutContextTypeChangedMode", ({mode}) => { whole = mode === "all"; clearTimeout(waits); waits = soonest = 0; boxes = new Map; wide(); });
    return {
        /// There are other elements in the tree, or another is chosen.
        came() { plan(SOON); },
        /// The engine says these have another `style`, and not which: a page that moves says so at every frame.
        touch(ids) { for (const id of ids) touched.add(id); plan(REST); },
        /// Document `id` is the one in frame `frameId`.
        frame(id, frameId) { frames.set(id, frameId); },
        begin(id) { root = id; soonest = 0; wide(); plan(SOON); },
        gone(ids) { for (const id of ids) { held.delete(id); touched.delete(id); frames.delete(id); hears.delete(id); boxes.delete(id); } },
        clear() { root = 0; frames.clear(); touched.clear(); boxes = new Map; letGo(); },
    };
})();
