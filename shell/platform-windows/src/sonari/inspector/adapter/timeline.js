// What a page does over time. The engine records everything by itself and hands it over at the end; what
// can be told while it happens (processor, memory, pictures, animations) is told then.
"use strict";
Mako.recorder = (() => {
    const {send, on} = Mako.cdp, say = Mako.say, add = (name, run) => Mako.commands[name] = run;
    const BEAT = 500, PICTURE = 150, WIDE = 400;
    const TRACED = ["devtools.timeline", "disabled-by-default-devtools.timeline", "disabled-by-default-devtools.timeline.stack", "v8.execute", "blink.console", "loading"];
    // What is being recorded, by the domain that asked, and what each says when it begins and ends.
    const parts = new Set, SAYS = {Timeline: ["recordingStarted", "recordingStopped"], ScriptProfiler: ["trackingStart", "trackingComplete"], CPUProfiler: ["trackingStart", "trackingComplete"], Memory: ["trackingStart", "trackingComplete"], Animation: ["trackingStart", "trackingComplete"], Heap: ["trackingStart", "trackingComplete"]};
    const PARTS = {ScriptProfiler: "ScriptProfiler", Timeline: "Timeline", CPU: "CPUProfiler", Memory: "Memory", Heap: "Heap", Animation: "Animation"};
    let instruments = [], itself = false, alone = false, running = false, ending, ended = new Set, beat = 0, was, busy = Promise.resolve(), trace, profiled = false, pictured = 0, samples = false;

    const measured = async () => Object.fromEntries((await send("Performance.getMetrics")).metrics.map((m) => [m.name, m.value]));
    let measuring;
    const measure = () => measuring ||= send("Performance.enable", {timeDomain: "timeTicks"});
    const unmeasure = () => {
        if (running || itself || !measuring)
            return;
        measuring = undefined;
        send("Performance.disable").catch(() => {});
    };
    const now = async () => { await measure(); return (await measured()).Timestamp; };
    const tell = (part, which, timestamp, more) => say(`${part}.${SAYS[part][which]}`, part === "Timeline" ? {[which ? "endTime" : "startTime"]: timestamp} : {timestamp, ...more});
    const share = (is, before, name) => Math.max(0, (is[name] - before[name]) / (is.Timestamp - before.Timestamp) * 100);

    const look = async () => {
        const is = await measured(), before = was;
        was = is;
        if (parts.has("CPUProfiler") && before && is.Timestamp > before.Timestamp) {
            const all = share(is, before, "ProcessTime"), main = Math.min(all, share(is, before, "ThreadTime"));
            // Of the process's other threads the engine tells only what they took together.
            say("CPUProfiler.trackingUpdate", {event: {timestamp: is.Timestamp, usage: all, threads: [{name: "Main Thread", usage: main, type: "main"}, {name: "Other Threads", usage: all - main, type: "webkit"}]}});
        }
        if (parts.has("Memory")) {
            const heap = await send("Runtime.getHeapUsage"), layers = Mako.layersSize();
            say("Memory.trackingUpdate", {event: {timestamp: is.Timestamp, categories: [{type: "javascript", size: heap.totalSize + (heap.backingStorageSize || 0)}, {type: "jit", size: 0}, {type: "images", size: 0}, {type: "layers", size: layers}, {type: "page", size: heap.embedderHeapUsedSize || 0}, {type: "other", size: 0}]}});
        }
    };

    on("Page.screencastFrame", ({data, metadata, sessionId}) => {
        const again = PICTURE - (performance.now() - pictured);
        setTimeout(() => send("Page.screencastFrameAck", {sessionId}).catch(() => {}), Math.max(0, again));
        pictured = performance.now();
        if (!running || !parts.has("Timeline"))
            return;
        // Dated by the clock on the wall, where all else is by the engine's own.
        now().then((is) => say("Timeline.eventRecorded", {record: {type: "Screenshot", startTime: is - Math.max(0, Date.now() / 1000 - metadata.timestamp), data: {imageData: "data:image/jpeg;base64," + data}}})).catch(() => {});
    });
    on("Tracing.dataCollected", ({value}) => trace?.events.push(...value));
    on("Tracing.tracingComplete", () => trace?.done());

    const start = () => busy = busy.then(async () => {
        if (running || !parts.size)
            return;
        running = true;
        was = undefined;
        // Of a page on its way elsewhere only the browser answers. What the page itself is asked for it hears
        // as soon as it is there, and is not waited for.
        const ready = [measure()], asked = [];
        // The engine hands the same recorder to one at a time.
        if (parts.has("Timeline") || parts.has("ScriptProfiler")) {
            const mine = {events: []};
            mine.whole = new Promise((done) => mine.done = done);
            ready.push(send("Tracing.start", {transferMode: "ReportEvents", traceConfig: {recordMode: "recordAsMuchAsPossible", includedCategories: TRACED, excludedCategories: ["*"]}}).then(() => trace = mine, () => {}));
        }
        if (parts.has("ScriptProfiler") && samples) {
            send("Profiler.enable");
            send("Profiler.setSamplingInterval", {interval: 1000});
            asked.push(send("Profiler.start").then(() => profiled = true, () => {}));
        }
        if (parts.has("Timeline") && instruments.includes("Screenshot"))
            ready.push(send("Page.startScreencast", {format: "jpeg", quality: 60, maxWidth: WIDE * devicePixelRatio | 0, maxHeight: WIDE * devicePixelRatio | 0}).catch(() => {}));
        if (parts.has("Animation"))
            asked.push(Mako.moves.watch());
        if (parts.has("Memory"))
            asked.push(Mako.layersSize.watch(true));
        await Promise.all(alone ? ready : ready.concat(asked));
        const began = await now();
        for (const part of parts)
            if (part !== "Heap") tell(part, 0, began);
        if (parts.has("Heap")) {
            const first = Mako.heap().then(({snapshotData}) => tell("Heap", 0, began, {snapshotData}));
            if (!alone) await first; else first.catch((e) => console.error(e));
        }
        if (parts.has("CPUProfiler") || parts.has("Memory")) {
            if (!alone) await look(); else was = await measured();
            const again = () => beat = setTimeout(() => look().catch(() => {}).then(() => beat && again()), BEAT);
            again();
        }
    }).catch((e) => { console.error(e); finish(new Set(parts)); });

    const finish = (ended) => busy = busy.then(async () => {
        if (!running)
            return;
        running = false;
        clearTimeout(beat);
        beat = 0;
        send("Page.stopScreencast").catch(() => {});
        const profile = profiled ? (await send("Profiler.stop").catch(() => ({}))).profile : undefined, last = await now().catch(() => NaN), told = trace;
        profiled = false;
        send("Profiler.disable").catch(() => {});
        if (told) {
            await send("Tracing.end").catch(() => told.done());
            await told.whole;
            trace = undefined;
        }
        // All that happened first: at the first word that it is over the inspector stops listening.
        const {records, scripts, collected} = told ? await Mako.story(told.events, last) : {records: [], scripts: [], collected: []};
        for (const collection of collected)
            say("Heap.garbageCollected", {collection});
        if (ended.has("Timeline"))
            for (const record of records)
                say("Timeline.eventRecorded", {record});
        const snapshotData = ended.has("Heap") ? (await Mako.heap()).snapshotData : undefined;
        if (ended.has("ScriptProfiler")) {
            for (const event of scripts)
                say("ScriptProfiler.trackingUpdate", {event});
            tell("ScriptProfiler", 1, last, {samples: samples ? {stackTraces: Mako.stacks(profile)} : undefined});
        }
        for (const part of ended)
            if (part !== "ScriptProfiler")
                tell(part, 1, last, part === "Heap" ? {snapshotData} : undefined);
        if (ended.has("Animation"))
            Mako.moves.rest();
        if (ended.has("Memory"))
            Mako.layersSize.watch(false);
        unmeasure();
    }).catch((e) => console.error(e));

    const over = () => {
        if (!ending)
            return;
        clearTimeout(ending);
        ending = undefined;
        // What nobody ended has nobody listening either.
        parts.clear();
        alone = false;
        finish(ended);
        ended = new Set;
    };
    // Each kind is asked for by itself, all of them in one go.
    const begin = (part) => {
        over();
        parts.add(part);
        Promise.resolve().then(start);
    };
    const end = (part) => {
        if (parts.delete(part))
            ended.add(part);
        ending ||= setTimeout(over, 30);
    };

    add("Timeline.enable", () => {});
    add("Timeline.disable", () => Mako.commands["Timeline.setAutoCaptureEnabled"]({enabled: false}));
    add("Timeline.start", () => { alone = false; begin("Timeline"); });
    add("Timeline.stop", () => end("Timeline"));
    add("Timeline.setAutoCaptureEnabled", async ({enabled}) => {
        itself = enabled;
        // To begin by itself it has to be able to tell the time already: a page that is held does not answer.
        await (enabled ? measure() : unmeasure());
        await Mako.awaited(enabled);
    });
    add("Timeline.setInstruments", ({instruments: to}) => { instruments = to; });
    add("ScriptProfiler.startTracking", ({includeSamples}) => { samples = !!includeSamples; begin("ScriptProfiler"); });
    add("ScriptProfiler.stopTracking", () => end("ScriptProfiler"));
    add("CPUProfiler.startTracking", () => begin("CPUProfiler"));
    add("CPUProfiler.stopTracking", () => end("CPUProfiler"));
    add("Memory.enable", () => {});
    add("Memory.disable", () => {});
    add("Memory.startTracking", () => begin("Memory"));
    add("Memory.stopTracking", () => end("Memory"));
    add("Heap.startTracking", () => begin("Heap"));
    add("Heap.stopTracking", () => end("Heap"));
    add("Animation.startTracking", () => begin("Animation"));
    add("Animation.stopTracking", () => end("Animation"));

    for (const leaving of ["Page.frameStartedNavigating", "Page.frameStartedLoading"])
        on(leaving, ({frameId}) => { if (frameId === WI.networkManager.mainFrame?.id) Mako.recorder.leaves(); });

    return {
        now,
        /// The page goes elsewhere, or is loaded again: recorded from there on when so asked.
        leaves() {
            // It is told to more than once of each load.
            if (!itself || running || parts.size || !instruments.length)
                return busy;
            say("Timeline.autoCaptureStarted", {});
            samples = true;
            for (const instrument of instruments)
                if (PARTS[instrument]) begin(PARTS[instrument]);
            alone = true;
            return start();
        },
    };
})();

/// What the engine recorded, as WebKit tells it: a tree of what happened inside of what.
Mako.story = async (events, over) => {
    const {send} = Mako.cdp;
    const pids = new Set;
    for (const e of events) {
        if (e.name === "TracingStartedInBrowser")
            for (const f of e.args.data?.frames || []) if (f.isOutermostMainFrame ?? !f.parent) pids.add(f.processId);
        if ((e.name === "FrameCommittedInBrowser" || e.name === "ProcessReadyInBrowser") && !e.args.data?.parent && e.args.data?.processId)
            pids.add(e.args.data.processId);
    }
    const mains = new Set(events.filter((e) => e.name === "thread_name" && e.args.name === "CrRendererMain" && pids.has(e.pid)).map((e) => `${e.pid}/${e.tid}`));
    const own = events.map((e, i) => [e, i]).filter(([e]) => mains.has(`${e.pid}/${e.tid}`) && /^[XBEIiR]$/.test(e.ph)).sort(([a, i], [b, j]) => a.ts - b.ts || (b.dur || 0) - (a.dur || 0) || i - j).map(([e]) => e);

    const at = (d) => d && {url: d.url || "", lineNumber: d.lineNumber, columnNumber: d.columnNumber};
    const about = (e) => e.args.data || e.args.beginData || {};
    // By the engine's names. Without a third part it is a moment and has no length.
    const KINDS = {
        RunTask: (e) => ["RenderingFrame", {}, 1],
        EventDispatch: (e) => ["EventDispatch", {type: about(e).type}, 1],
        TimerFire: (e) => ["TimerFire", {timerId: about(e).timerId}, 1],
        FireAnimationFrame: (e) => ["FireAnimationFrame", {id: about(e).id}, 1],
        FunctionCall: (e) => ["FunctionCall", {scriptName: about(e).url || "", scriptLine: about(e).lineNumber, scriptColumn: about(e).columnNumber}, 1],
        EvaluateScript: (e) => ["EvaluateScript", at(about(e)), 1],
        "v8.evaluateModule": (e) => ["EvaluateScript", {lineNumber: 1, columnNumber: 1, ...at(about(e))}, 1],
        UpdateLayoutTree: (e) => ["RecalculateStyles", {}, 1],
        Layout: (e) => ["Layout", {root: e.args.endData?.layoutRoots?.[0]?.quads?.[0] || [0, 0, 0, 0, 0, 0, 0, 0], node: e.args.endData?.layoutRoots?.[0]?.nodeId}, 1],
        Paint: (e) => ["Paint", {clip: about(e).clip || [0, 0, 0, 0, 0, 0, 0, 0], node: about(e).nodeId}, 1],
        Commit: (e) => ["Composite", {}, 1], CompositeLayers: (e) => ["Composite", {}, 1],
        ScheduleStyleRecalculation: () => ["ScheduleStyleRecalculation", {}],
        InvalidateLayout: (e) => ["InvalidateLayout", {node: about(e).nodeId}],
        TimerInstall: (e) => ["TimerInstall", {timerId: about(e).timerId, timeout: about(e).timeout, singleShot: !!about(e).singleShot}],
        TimerRemove: (e) => ["TimerRemove", {timerId: about(e).timerId}],
        RequestAnimationFrame: (e) => ["RequestAnimationFrame", {id: about(e).id}],
        CancelAnimationFrame: (e) => ["CancelAnimationFrame", {id: about(e).id}],
        TimeStamp: (e) => ["TimeStamp", {message: about(e).message || about(e).name || ""}],
        firstContentfulPaint: () => ["FirstContentfulPaint", {}],
        "largestContentfulPaint::Candidate": (e) => ["LargestContentfulPaint", {area: about(e).size, node: about(e).nodeId}],
    };
    const CALLS = /^(TimerFire|EventDispatch|FireAnimationFrame|ObserverCallback|FunctionCall)$/, SCRIPT = /^(FunctionCall|EvaluateScript)$/;
    const records = [], scripts = [], collected = [], open = [], placed = [], seconds = (us) => us / 1e6;
    const close = (until) => {
        while (open.length && open.at(-1).ends <= until) open.pop();
    };
    let largest;
    for (const e of own) {
        const start = seconds(e.ts);
        if (e.ph === "E") {
            const at = open.findLastIndex((o) => o.name === e.name && o.ends === Infinity);
            if (at >= 0) { if (open[at].record) open[at].record.endTime = start; open.length = at; }
            continue;
        }
        close(e.ts);
        const long = e.ph === "X" || e.ph === "B", ends = e.ph === "X" ? e.ts + (e.dur || 0) : e.ph === "B" ? Infinity : e.ts, endTime = ends === Infinity ? over : seconds(ends);
        if (/^M(aj|in)orGC$/.test(e.name))
            collected.push({type: e.name === "MajorGC" ? "full" : "partial", startTime: start, endTime});
        const inside = open.some((o) => SCRIPT.test(o.record?.type));
        if (e.name === "RunMicrotasks" && !inside && ends - e.ts > 20)
            scripts.push({startTime: start, endTime, type: "Microtask"});
        const kind = KINDS[e.name]?.(e);
        if (!kind) {
            if (long) open.push({name: e.name, ends});
            continue;
        }
        const parent = open.findLast((o) => o.record)?.record;
        let [type, data, lasts] = kind;
        if (type === "FunctionCall" && !CALLS.test(parent?.type))
            [type, data] = ["EvaluateScript", at(about(e))];
        const record = {type, data, startTime: start}, stack = about(e).stackTrace;
        if (lasts)
            record.endTime = endTime;
        if (stack?.length && type !== "EvaluateScript")
            record.stackTrace = {callFrames: stack.map((f) => ({functionName: f.functionName, url: f.url, scriptId: String(f.scriptId), lineNumber: f.lineNumber, columnNumber: f.columnNumber - 1}))};
        if (data.node !== undefined)
            placed.push(data);
        if (SCRIPT.test(type) && !inside)
            scripts.push({startTime: start, endTime, type: "Other"});
        // Of the largest pictures only the last one stays.
        if (type === "LargestContentfulPaint") { if (largest) largest.type = ""; largest = record; }
        parent ? (parent.children ||= []).push(record) : records.push(record);
        if (long) open.push({name: e.name, ends, record});
    }
    if (placed.length) {
        const backendNodeIds = [...new Set(placed.map((d) => d.node))], {nodeIds = []} = await send("DOM.pushNodesByBackendIdsToFrontend", {backendNodeIds}).catch(() => ({})), known = new Map(backendNodeIds.map((id, i) => [id, nodeIds[i]]));
        for (const d of placed) { if (known.get(d.node)) d.nodeId = known.get(d.node); delete d.node; }
    }
    const kept = (list) => list.filter((r) => { if (r.children) r.children = kept(r.children); return r.type && (r.type !== "RenderingFrame" || r.children?.length); });
    return {records: kept(records), scripts, collected};
};

/// The samples of what ran, each with the function it was in first.
Mako.stacks = (profile) => {
    if (!profile)
        return [];
    const nodes = new Map(profile.nodes.map((n) => [n.id, n])), up = new Map, known = new Map;
    for (const n of profile.nodes)
        for (const c of n.children || []) up.set(c, n.id);
    const frames = (id) => {
        if (!known.has(id)) {
            const {callFrame: f} = nodes.get(id), above = up.has(id) ? frames(up.get(id)) : [];
            known.set(id, /^\((root|program|idle|garbage collector)\)$/.test(f.functionName) ? above : [{sourceID: f.scriptId, name: f.functionName, line: f.lineNumber + 1, column: f.columnNumber + 1, url: f.url, expressionLocation: undefined}, ...above]);
        }
        return known.get(id);
    };
    let at = profile.startTime;
    return profile.samples.map((id, i) => ({timestamp: (at += profile.timeDeltas[i]) / 1e6, stackFrames: frames(id)})).filter((s) => s.stackFrames.length);
};
