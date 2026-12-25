// What is marked on the page: the element under the mouse, the one to be picked, grids and flex
// boxes, rulers, what is painted. And how the page is made to look: printed, dark, without motion.
"use strict";
(() => {
    const {send, on} = Mako.cdp, say = Mako.say, add = (name, run) => Mako.commands[name] = run;
    const clear = {r: 0, g: 0, b: 0, a: 0}, faint = (c, a) => ({...c, a: (c.a ?? 1) * a});
    // Colours made from others have fractions, which this engine takes for no colour.
    const whole = (of) => Array.isArray(of) ? of.map(whole) : of && typeof of === "object" ? Object.fromEntries(Object.entries(of).map(([name, v]) => [name, /^[rgb]$/.test(name) ? Math.round(v) : whole(v)])) : of;
    let marks = false, rulers = false;

    const gridLook = (c) => c && {
        showGridExtensionLines: !!c.showExtendedGridLines, showPositiveLineNumbers: !!c.showLineNumbers, showNegativeLineNumbers: !!c.showLineNumbers, showAreaNames: !!c.showAreaNames,
        showLineNames: !!c.showLineNames, showTrackSizes: !!c.showTrackSizes, gridBorderColor: c.gridColor, rowLineColor: c.gridColor, columnLineColor: c.gridColor, areaBorderColor: c.gridColor,
        rowGapColor: clear, columnGapColor: clear, rowHatchColor: faint(c.gridColor, 0.5), columnHatchColor: faint(c.gridColor, 0.5),
    };
    const flexLook = (c) => {
        const line = c && {color: c.flexColor, pattern: "solid"}, gap = c && {hatchColor: faint(c.flexColor, 0.5)};
        return c && {containerBorder: line, itemSeparator: line, lineSeparator: line, mainDistributedSpace: gap, crossDistributedSpace: gap, rowGapSpace: gap, columnGapSpace: gap};
    };
    const look = (c = {}, p = {}) => ({
        showInfo: !!c.showInfo, showStyles: false, showAccessibilityInfo: false, showRulers: rulers || !!p.showRulers, showExtensionLines: rulers || !!p.showRulers,
        contentColor: c.contentColor, paddingColor: c.paddingColor, borderColor: c.borderColor, marginColor: c.marginColor,
        gridHighlightConfig: gridLook(p.gridOverlayConfig), flexContainerHighlightConfig: flexLook(p.flexOverlayConfig),
    });
    // Not waited for: what is asked next goes right behind it, and a mark taken back at once is not
    // taken back before it is there.
    const overlay = () => { if (!marks) { marks = true; send("DOM.enable").catch(() => {}); send("Overlay.enable").catch(() => marks = false); } };
    const show = (method, params) => { overlay(); return send(`Overlay.${method}`, whole(params)).then(() => {}); };

    add("DOM.highlightNode", (p) => show("highlightNode", {nodeId: p.nodeId, objectId: p.objectId, highlightConfig: look(p.highlightConfig, p)}));
    add("DOM.highlightNodeList", (p) => p.nodeIds.length ? show("highlightNode", {nodeId: p.nodeIds[0], highlightConfig: look(p.highlightConfig, p)}) : undefined);
    add("DOM.highlightSelector", async (p) => {
        overlay();
        // The engine marks one element and all others the selector fits.
        const selector = p.selectorString.replace(/::?(?:before|after|marker|first-line|first-letter|selection|placeholder|backdrop)\b/g, "") || "*";
        const {result} = await send("Runtime.evaluate", {expression: `document.querySelector(${JSON.stringify(selector)})`, objectGroup: "mako-marks", silent: true});
        if (result.subtype === "node")
            await show("highlightNode", {objectId: result.objectId, selector: p.selectorString, highlightConfig: look(p.highlightConfig, p)});
    });
    add("DOM.highlightRect", ({x, y, width, height, color, outlineColor}) => show("highlightRect", {x, y, width, height, color, outlineColor}));
    add("DOM.highlightQuad", ({quad, color, outlineColor}) => show("highlightQuad", {quad, color, outlineColor}));
    add("DOM.hideHighlight", async () => { if (marks) await send("Overlay.hideHighlight"); });
    add("DOM.setInspectModeEnabled", async (p) => {
        await show("setInspectMode", {mode: p.enabled ? "searchForNode" : "none", highlightConfig: look({...p.highlightConfig, showInfo: true}, p)});
        // The keys go to the page then, with Escape among them.
        if (p.enabled)
            Mako.cdp.tell({front: "page"});
    });
    on("Overlay.inspectNodeRequested", ({backendNodeId}) => { send("Overlay.setInspectMode", {mode: "none", highlightConfig: {}}); Mako.inspect(backendNodeId); });
    on("Overlay.inspectModeCanceled", () => { WI.domManager.inspectModeEnabled = false; Mako.cdp.tell({front: "inspector"}); });

    // Those that stay until they are taken back.
    const grids = new Map, flexes = new Map;
    const drawGrids = () => show("setShowGridOverlays", {gridNodeHighlightConfigs: [...grids].map(([nodeId, c]) => ({nodeId, gridHighlightConfig: gridLook(c)}))});
    const drawFlexes = () => show("setShowFlexOverlays", {flexNodeHighlightConfigs: [...flexes].map(([nodeId, c]) => ({nodeId, flexContainerHighlightConfig: flexLook(c)}))});
    add("DOM.showGridOverlay", ({nodeId, gridOverlayConfig}) => { grids.set(nodeId, gridOverlayConfig); return drawGrids(); });
    add("DOM.hideGridOverlay", ({nodeId}) => { nodeId === undefined ? grids.clear() : grids.delete(nodeId); return drawGrids(); });
    add("DOM.showFlexOverlay", ({nodeId, flexOverlayConfig}) => { flexes.set(nodeId, flexOverlayConfig); return drawFlexes(); });
    add("DOM.hideFlexOverlay", ({nodeId}) => { nodeId === undefined ? flexes.clear() : flexes.delete(nodeId); return drawFlexes(); });
    on("DOM.documentUpdated", () => {
        if (grids.size) { grids.clear(); drawGrids(); }
        if (flexes.size) { flexes.clear(); drawFlexes(); }
    });
    add("Page.setShowRulers", ({result}) => { rulers = result; });
    add("Page.setShowPaintRects", ({result}) => show("setShowPaintRects", {result}));

    // How the page looks to its styles. The engine takes both at once.
    let media = "";
    const features = new Map, NAMES = {PrefersReducedMotion: "prefers-reduced-motion", PrefersContrast: "prefers-contrast", PrefersColorScheme: "prefers-color-scheme"};
    const VALUES = {NoPreference: "no-preference", Reduce: "reduce", More: "more", Light: "light", Dark: "dark"};
    const emulate = () => send("Emulation.setEmulatedMedia", {media, features: [...features].map(([name, value]) => ({name, value}))}).then(() => {});
    add("Page.setEmulatedMedia", (p) => { media = p.media; return emulate(); });
    add("Page.overrideUserPreference", ({name, value}) => { value ? features.set(NAMES[name], VALUES[value]) : features.delete(NAMES[name]); return emulate(); });
    /// What the computer itself asks for, before anything is made to look otherwise.
    Mako.preferences = async () => {
        const {result} = await send("Runtime.evaluate", {expression: "['(prefers-reduced-motion:reduce)','(prefers-contrast:more)','(prefers-color-scheme:dark)'].map((q)=>matchMedia(q).matches)", returnByValue: true});
        const [still, contrast, dark] = result.value;
        say("Page.defaultUserPreferencesDidChange", {preferences: [{name: "PrefersReducedMotion", value: still ? "Reduce" : "NoPreference"}, {name: "PrefersContrast", value: contrast ? "More" : "NoPreference"}, {name: "PrefersColorScheme", value: dark ? "Dark" : "Light"}]});
    };

    // Pictures of a part of the page, whole, also what is out of sight.
    const picture = async (x, y, width, height) => {
        const {data} = await send("Page.captureScreenshot", {format: "png", captureBeyondViewport: true, clip: {x, y, width, height, scale: 1}});
        return {dataURL: `data:image/png;base64,${data}`};
    };
    add("Page.snapshotNode", async ({nodeId}) => {
        const {model: {border: b}} = await send("DOM.getBoxModel", {nodeId}), {cssVisualViewport: v} = await send("Page.getLayoutMetrics");
        const xs = [b[0], b[2], b[4], b[6]], ys = [b[1], b[3], b[5], b[7]], x = Math.min(...xs), y = Math.min(...ys);
        return picture(x + v.pageX, y + v.pageY, Math.max(...xs) - x, Math.max(...ys) - y);
    });
    add("Page.snapshotRect", async ({x, y, width, height, coordinateSystem}) => {
        const {cssVisualViewport: v} = await send("Page.getLayoutMetrics"), page = coordinateSystem === "Page";
        return picture(x + (page ? 0 : v.pageX), y + (page ? 0 : v.pageY), width, height);
    });
})();
