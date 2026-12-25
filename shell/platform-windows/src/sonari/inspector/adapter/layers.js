// The layers the page is drawn in. The engine is asked of them only while someone looks.
"use strict";
(() => {
    const {send, on} = Mako.cdp, say = Mako.say, add = (name, run) => Mako.commands[name] = run;
    // How often what moves is told again, and how long nobody has to look for the engine to be left alone.
    const AGAIN = 250, ALONE = 2000, MOST = 4096;
    let known, first, hushed = true, last = 0, soon = 0, alone = 0;
    const why = {
        transform3D: /^Transform3D|^Trivial3DTransform/, video: /^Video/, canvas: /^Canvas/, plugin: /^Plugin/, iFrame: /^IFrame/, backfaceVisibilityHidden: /^BackfaceVisibility/,
        animation: /^Active\w+Animation/, filters: /^(BackdropFilter|Filter)/, positionFixed: /^(Fixed|UndoOverscroll)/, positionSticky: /^Sticky/, overflowScrollingTouch: /^(OverflowScroll|Scrollbar)/,
        overlap: /Overlap/, negativeZIndexChildren: /^NegativeZIndex/, transformWithCompositedDescendants: /^TransformWith/, opacityWithCompositedDescendants: /^OpacityWith/, maskWithCompositedDescendants: /^MaskWith/,
        reflectionWithCompositedDescendants: /^ReflectionWith/, filterWithCompositedDescendants: /^FilterWith/, blendingWithCompositedDescendants: /^BlendingWith/, isolatesCompositedBlendingDescendants: /^Isolate/,
        perspective: /^Perspective/, preserve3D: /^Preserve3D/, willChange: /^WillChange/, root: /^Root/,
    };

    const leave = () => {
        if (weighed)
            return;
        known = undefined;
        send("LayerTree.disable").catch(() => {});
    };
    on("LayerTree.layerTreeDidChange", ({layers}) => {
        // Told without them when nothing is drawn yet.
        if (!layers)
            return;
        known = layers;
        first?.();
        if (hushed)
            return;
        hushed = true;
        clearTimeout(soon);
        soon = setTimeout(() => {
            last = performance.now();
            say("LayerTree.layerTreeDidChange", {});
            clearTimeout(alone);
            alone = setTimeout(leave, ALONE);
        }, Math.max(0, last + AGAIN - performance.now()));
    });
    const layers = async () => {
        if (!known) {
            const told = new Promise((resolve) => { first = resolve; setTimeout(resolve, 1000); });
            await send("LayerTree.enable");
            // It tells of them with the next picture of the page, which a page at rest does not make.
            await send("Runtime.evaluate", {expression: "requestAnimationFrame(()=>{})", silent: true});
            await told;
        }
        return known || [];
    };

    /// What they take of memory, while it is recorded.
    let weighed = false;
    Mako.layersSize = () => (known || []).reduce((all, l) => all + (l.drawsContent ? l.width * l.height * 4 : 0), 0);
    Mako.layersSize.watch = async (on) => {
        weighed = on;
        if (on)
            await layers();
        else if (hushed)
            leave();
    };

    add("LayerTree.enable", () => {});
    add("LayerTree.disable", () => {});
    add("LayerTree.layersForNode", async ({nodeId}) => {
        clearTimeout(alone);
        const all = (await layers()).filter((l) => l.drawsContent && l.backendNodeId && l.width && l.height);
        hushed = false;
        const [{node: from}, {contentSize, cssContentSize, cssVisualViewport: seen}] = await Promise.all([send("DOM.describeNode", {nodeId}), send("Page.getLayoutMetrics")]);
        let own = all;
        if (from.nodeType !== 9) {
            const inside = new Set, walk = (n) => { inside.add(n.backendNodeId); [n.children, n.shadowRoots, n.pseudoElements, n.contentDocument].flat().filter(Boolean).forEach(walk); };
            walk((await send("DOM.describeNode", {nodeId, depth: -1, pierce: true})).node);
            own = all.filter((l) => inside.has(l.backendNodeId));
        }
        if (!own.length)
            return {layers: []};
        const {nodeIds} = await send("DOM.pushNodesByBackendIdsToFrontend", {backendNodeIds: own.map((l) => l.backendNodeId)});
        const dot = (contentSize.width / cssContentSize.width || 1) * (seen.scale || 1);
        return {layers: own.map((l, i) => {
            const m = l.transform || [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
            const corners = [[0, 0], [l.width, 0], [0, l.height], [l.width, l.height]].map(([x, y]) => { const w = m[3] * x + m[7] * y + m[15] || 1; return [(m[0] * x + m[4] * y + m[12]) / w / dot + seen.pageX, (m[1] * x + m[5] * y + m[13]) / w / dot + seen.pageY]; });
            const [left, top, right, bottom] = [Math.min(...corners.map((c) => c[0])), Math.min(...corners.map((c) => c[1])), Math.max(...corners.map((c) => c[0])), Math.max(...corners.map((c) => c[1]))].map(Math.round);
            const node = WI.domManager.nodeForId(nodeIds[i]), pseudo = node?.isPseudoElement() ? node.pseudoType() : undefined;
            const said = {
                layerId: l.layerId, nodeId: pseudo ? node.parentNode.id : nodeIds[i], bounds: {x: left, y: top, width: right - left, height: bottom - top},
                compositedBounds: {x: 0, y: 0, width: Math.round(l.width / dot), height: Math.round(l.height / dot)}, paintCount: l.paintCount, memory: l.width * l.height * 4,
            };
            if (node?.isInShadowTree?.()) said.isInShadowTree = true;
            if (pseudo) Object.assign(said, {isGeneratedContent: true, pseudoElementId: String(nodeIds[i]), pseudoElement: pseudo});
            return said;
        })};
    });
    add("LayerTree.reasonsForCompositingLayer", async ({layerId}) => {
        const {compositingReasonIds = []} = await send("LayerTree.compositingReasons", {layerId});
        return {compositingReasons: Object.fromEntries(Object.entries(why).filter(([, is]) => compositingReasonIds.some((id) => is.test(id))).map(([name]) => [name, true]))};
    });
    add("LayerTree.requestContent", async ({layerId}) => {
        const {width, height, backendNodeId} = (known || []).find((l) => l.layerId === layerId) || {};
        if (!width)
            throw new Error("Missing render layer for given layerId");
        // What a page draws by itself is not in the list the engine makes a picture from.
        if ((await send("DOM.describeNode", {backendNodeId})).node.localName === "canvas") {
            const {object} = await send("DOM.resolveNode", {backendNodeId, objectGroup: "mako-layers"});
            const {result} = await send("Runtime.callFunctionOn", {objectId: object.objectId, silent: true, returnByValue: true, functionDeclaration: "function(){try{return this.toDataURL()}catch{return ''}}"});
            send("Runtime.releaseObjectGroup", {objectGroup: "mako-layers"}).catch(() => {});
            return {content: result.value || ""};
        }
        const {snapshotId} = await send("LayerTree.makeSnapshot", {layerId});
        try {
            return {content: (await send("LayerTree.replaySnapshot", {snapshotId, scale: Math.min(1, MOST / Math.max(width, height))})).dataURL};
        } finally {
            send("LayerTree.releaseSnapshot", {snapshotId}).catch(() => {});
        }
    });
})();
