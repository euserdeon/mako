// What the inspector does otherwise here than on a Mac. Read after all of it.
"use strict";
(() => {
    // The keys of this computer, as the rest of Sonari writes them.
    const {Modifier, Key} = WI.KeyboardShortcut;
    const NAMES = new Map([[Key.Backspace, "Backspace"], [Key.Tab, "Tab"], [Key.Enter, "Enter"], [Key.Escape, "Esc"], [Key.PageUp, "Page Up"], [Key.PageDown, "Page Down"], [Key.End, "End"], [Key.Home, "Home"], [Key.Delete, "Delete"]]);
    Object.defineProperty(WI.KeyboardShortcut.prototype, "displayName", {get() {
        const said = [[Modifier.Control | Modifier.Command, "Ctrl"], [Modifier.Option, "Alt"], [Modifier.Shift, "Shift"]].filter(([bit]) => this.modifiers & bit).map(([, name]) => name);
        return [...said, NAMES.get(this.key) || this.key.toString()].join("+");
    }});
    WI._updateAccentColorClass = () => {};
    // Told as one of the older kind of page, which has no pictures of it; ours has.
    WI.ScreenshotsInstrument.supported = () => InspectorBackend.Enum.Timeline.Instrument.Screenshot;
    // Its row is there from the start, as in Safari: what is recorded was settled before this was read.
    WI.timelineManager._enabledTimelineTypesSetting = new WI.Setting("enabled-instrument-types", WI.TimelineManager.defaultTimelineTypes());
    // The layers are drawn again when something moved, and not at every picture of the screen.
    const layers = WI.Layers3DContentView.prototype, begun = layers.initialLayout;
    layers.initialLayout = function() {
        begun.call(this);
        this._renderer.setPixelRatio(devicePixelRatio);
        this._controls.addEventListener("change", () => this._animate());
        matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => this._animate());
        this._animate();
    };
    layers._animate = function() {
        this._still = 0;
        if (this._animationFrameRequestId || !this._controls || !this.isAttached)
            return;
        const draw = () => {
            this._controls.update();
            this._restrictPan();
            this._renderer.render(this._scene, this._camera);
            this._animationFrameRequestId = ++this._still < 3 ? requestAnimationFrame(draw) : null;
        };
        this._animationFrameRequestId = requestAnimationFrame(draw);
    };
    for (const name of ["_updateLayers", "_applyLayerGroupStyle", "_centerOnSelection", "_resetCamera", "_createLayerMesh", "_disposeLayerGroupChildren"]) {
        const does = layers[name];
        layers[name] = function(...given) {
            this._animate();
            return does.apply(this, given);
        };
    }

    // The tree is drawn again at once when the page changes. On one that never rests that would be at
    // every frame: it takes a part of the time only, and what came meanwhile is drawn together.
    const updater = WI.DOMTreeUpdater.prototype, update = updater._updateModifiedNodes, SHARE = 20;
    updater._updateModifiedNodes = function() {
        const now = performance.now(), rest = (this._makoRests || 0) - now;
        if (rest > 0) {
            this._makoLater ||= setTimeout(() => { this._makoLater = 0; this._updateModifiedNodes(); }, rest);
            return;
        }
        update.call(this);
        // Laid out here, to be counted: it would be in a moment anyway.
        this._treeOutline.element.offsetHeight;
        const done = performance.now();
        this._makoRests = done + (done - now) * SHARE;
    };

    // What changed is lit and fades. What changes again meanwhile is lit anew, and so stays lit while it
    // keeps on: held so, without an animation that draws the same at every frame. It fades once it rests.
    const row = WI.DOMTreeElement.prototype, lit = row._createModifiedAnimation;
    row._createModifiedAnimation = function(name, value, element) {
        const was = this._recentlyModifiedAttributes.get(name)?.value ?? value;
        lit.call(this, name, value, element);
        if (was !== value) {
            element.style.setProperty("animation-delay", "600ms");
            element.style.setProperty("animation-fill-mode", "backwards");
        }
    };

    // Safari is told of canvases, animations and what led to each call for free. Here the page pays for it:
    // only when somebody looks.
    const shows = (tab, run) => { const shown = tab.prototype.attached; tab.prototype.attached = function() { shown.call(this); run(); }; };
    shows(WI.GraphicsTabContentView, () => { Mako.canvases(); Mako.moves.look(); });
    shows(WI.SourcesTabContentView, Mako.trace);
    shows(WI.ConsoleTabContentView, Mako.trace);
    const drawer = WI._consoleDrawerCollapsedStateDidChange;
    WI._consoleDrawerCollapsedStateDidChange = function(event) { drawer.call(this, event); if (!WI.consoleDrawer.collapsed) Mako.trace(); };
    for (const [name, run] of Object.entries(Mako.commands))
        if (/^(Debugger\.(pause|add\w*Breakpoint|set\w*Breakpoint(ByUrl)?)|DOMDebugger\.set\w+|DOM\.setBreakpointForEventListener)$/.test(name))
            Mako.commands[name] = (p) => { Mako.trace(); return run(p); };

    // Sonari's Develop menu begins a recording and ends it.
    WI.timelineManager.addEventListener(WI.TimelineManager.Event.CapturingStateChanged, () => Mako.cdp.tell({recording: WI.timelineManager.isCapturing()}), Mako);
})();
