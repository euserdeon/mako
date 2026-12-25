// What the inspector expects of the browser it is in (WebKit's InspectorFrontendHost).
"use strict";
Mako.commands = {};
Mako.failures = [];
Mako.zoom = 1;
globalThis.InspectorFrontendHost = {
    supportsShowCertificate: false,
    isRemote: false,
    inspectionLevel: 1,
    debuggableInfo: {debuggableType: "page", targetPlatformName: "windows", targetBuildVersion: undefined, targetProductVersion: undefined, targetIsSimulator: false},
    platform: "windows",
    platformVersionName: "tahoe",
    supportsDiagnosticLogging: false,
    supportsWebExtensions: false,
    backendCommandsURL: "Protocol/InspectorBackendCommands.js",
    connect() {},
    loaded() { WI.updateVisibilityState(true); Mako.cdp.tell({loaded: true}); queueMicrotask(Mako.begin); },
    closeWindow() { Mako.cdp.tell({close: true}); },
    reopen() { location.reload(); },
    reset() { this.reopen(); },
    bringToFront() { Mako.cdp.tell({front: "inspector"}); },
    inspectedURLChanged(title) { Mako.cdp.tell({title}); },
    showCertificate() { return false; },
    // The page is zoomed as any other: its own pixels are the larger ones then.
    setZoomFactor(zoom) { if (zoom !== Mako.zoom) Mako.cdp.tell({zoom: Mako.zoom = zoom}); },
    zoomFactor() { return Mako.zoom; },
    setForcedAppearance(look) { Mako.cdp.tell({look: look || "auto"}); },
    userInterfaceLayoutDirection() { return "ltr"; },
    supportsDockSide(side) { return true; },
    requestSetDockSide(side) { Mako.cdp.tell({dock: side}); },
    setAttachedWindowHeight(size) { Mako.cdp.tell({size}); },
    setAttachedWindowWidth(size) { Mako.cdp.tell({size}); },
    setSheetRect() {},
    startWindowDrag() { Mako.cdp.tell({drag: true}); },
    // Its window is dragged as any is, from here on.
    moveWindowBy() { Mako.cdp.tell({drag: true}); },
    copyText(copy) { Mako.cdp.tell({copy}); },
    killText(copy) { Mako.cdp.tell({copy}); },
    openURLExternally(open) { Mako.cdp.tell({open}); },
    canSave(mode) { return mode === "single-file"; },
    save([{url, content, base64Encoded: base64}], as) { Mako.cdp.tell({save: {url, content, base64}, as}); },
    canLoad() { return false; },
    getPath() { return null; },
    canPickColorFromScreen() { return "EyeDropper" in window; },
    async pickColorFromScreen() { try { return (await new EyeDropper().open()).sRGBHex; } catch { return null; } },
    revealFileExternally() {},
    showContextMenu(event, menu) { Mako.cdp.tell({menu, at: [event.clientX, event.clientY].map((n) => n * devicePixelRatio)}); },
    dispatchEventAsContextMenuEvent({target, clientX, clientY, screenX, screenY, button, ctrlKey, altKey, shiftKey, metaKey}) {
        target.dispatchEvent(new MouseEvent("contextmenu", {bubbles: true, cancelable: true, composed: true, view: window, clientX, clientY, screenX, screenY, button, ctrlKey, altKey, shiftKey, metaKey}));
    },
    sendMessageToBackend(message) { Mako.asked(JSON.parse(message)); },
    unbufferedLog(message) { console.log(message); },
    isUnderTest() { return false; },
    beep() {},
    inspectInspector() {},
    isBeingInspected() { return false; },
    setAllowsInspectingInspector() {},
    logDiagnosticEvent() {},
    engineeringSettingsAllowed() { return false; },
};

// What Sonari says to the inspector, beside the page's answers.
Mako.told = (said) => {
    const api = InspectorFrontendAPI;
    if (said.accent)
        document.documentElement.style.setProperty("--mako-accent", said.accent);
    if ("docks" in said)
        api.setDockingUnavailable(!said.docks);
    if (said.dock)
        api.setDockSide(said.dock);
    if (said.at)
        Mako.inspectAt(...said.at).catch((error) => Mako.failures.push(`at ${said.at}: ${error.message}`));
    if ("menu" in said) {
        if (said.menu !== null)
            api.contextMenuItemSelected(said.menu);
        api.contextMenuCleared();
    }
    switch (said.show) {
    case "console": return api.showConsole();
    case "resources": return api.showResources();
    // The recording begins, or ends where there is one.
    case "record": return api.setTimelineProfilingEnabled(!WI.targetsAvailable() || !WI.timelineManager.isCapturing());
    // Asked for again, it is no longer wanted.
    case "pick": return api.setElementSelectionEnabled(!WI.targetsAvailable() || !WI.domManager.inspectModeEnabled);
    }
};

// An answer, or an event, for the inspector. What comes before all of it is there waits: nobody would
// hear it.
{
    let early = [];
    const dispatch = (said) => early ? early.push(said) : InspectorBackend.dispatch(said);
    Mako.begin = () => { const all = early || []; early = null; all.forEach(dispatch); };
    Mako.dispatch = dispatch;
}
Mako.say = (method, params) => Mako.dispatch({method, params});
Mako.asked = async ({id, method, params = {}}) => {
    let said;
    try {
        const run = Mako.commands[method];
        if (!run)
            throw new Error(`'${method}' was not found`);
        said = {id, result: await run(params) || {}};
    } catch (error) {
        Mako.failures.push(`${method}: ${error.message}`);
        said = {id, error: {code: -32000, message: error.message}};
    }
    Mako.dispatch(said);
};
