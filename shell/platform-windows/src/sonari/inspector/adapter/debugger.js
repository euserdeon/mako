// The debugger: the scripts, where they stop, and what they hold when they do.
"use strict";
(() => {
    const {send, on} = Mako.cdp, say = Mako.say, add = (name, run) => Mako.commands[name] = run;
    const nothing = () => ({});

    // ----- The scripts -----
    const scripts = new Map;
    const forget = () => { scripts.clear(); source = null; };
    on("Debugger.scriptParsed", (p) => {
        scripts.set(p.scriptId, p);
        say("Debugger.scriptParsed", {
            scriptId: p.scriptId, url: p.hasSourceURL ? "" : p.url, sourceURL: p.hasSourceURL ? p.url : undefined, startLine: p.startLine, startColumn: p.startColumn, endLine: p.endLine, endColumn: p.endColumn,
            executionContextId: p.executionContextId, scriptType: p.scriptLanguage === "WebAssembly" ? "webassembly" : p.isModule ? "module" : "program",
            isContentScript: p.executionContextAuxData?.type === "isolated" || undefined, sourceMapURL: p.sourceMapURL || undefined,
        });
        if (ranges.has(p.url))
            hideRanges(p);
    });
    on("Debugger.scriptFailedToParse", async (p) => {
        const {scriptSource} = await send("Debugger.getScriptSource", {scriptId: p.scriptId}).catch(() => ({scriptSource: ""}));
        say("Debugger.scriptFailedToParse", {url: p.url, scriptSource, startLine: p.startLine, errorLine: p.endLine, errorMessage: ""});
    });
    on("Runtime.executionContextsCleared", () => { forget(); say("Debugger.globalObjectCleared", {}); });
    add("Debugger.enable", async () => { await send("Debugger.enable", {maxScriptsCacheSize: 1e8}); await stops(); });
    add("Debugger.disable", () => { forget(); calm(); return send("Debugger.disable"); });
    add("Debugger.getScriptSource", async ({scriptId}) => ({scriptSource: (await send("Debugger.getScriptSource", {scriptId})).scriptSource}));
    add("Debugger.searchInContent", ({scriptId, query, caseSensitive, isRegex}) => send("Debugger.searchInContent", {scriptId, query, caseSensitive: !!caseSensitive, isRegex: !!isRegex}));
    add("Debugger.getBreakpointLocations", async ({start, end}) => ({locations: (await send("Debugger.getPossibleBreakpoints", {start, end})).locations.map(at)}));
    add("Debugger.getFunctionDetails", async ({functionId}) => {
        const {result, internalProperties = []} = await send("Runtime.getProperties", {objectId: functionId, ownProperties: true});
        const place = internalProperties.find((x) => x.name === "[[FunctionLocation]]")?.value?.value;
        if (!place)
            throw new Error("Function has no location");
        const named = (name) => { const value = result.find((x) => x.name === name)?.value; return value?.type === "string" ? value.value : undefined; };
        return {details: {location: at(place), name: named("name"), displayName: named("displayName")}};
    });
    // To tell what led to each timer and promise, all of them are written down while the page runs: one
    // that has many goes at a quarter of its pace. It is not done before somebody may read it.
    let behind = 0, traced = false;
    const trace = () => send("Debugger.setAsyncCallStackDepth", {maxDepth: traced ? behind : 0});
    Mako.trace = () => { if (!traced) { traced = true; trace().catch(() => {}); } };
    add("Debugger.setAsyncStackTraceDepth", ({depth}) => { behind = depth; return trace(); });
    const at = ({scriptId, lineNumber, columnNumber}) => ({scriptId, lineNumber, columnNumber});

    // ----- What it does not stop in -----
    const hidden = new Map, ranges = new Map;
    const exactly = (text) => text.replace(/[.*+?^${}()|[\]\\\/]/g, "\\$&");
    const hideRanges = (script) => send("Debugger.setBlackboxedRanges", {scriptId: script.scriptId, positions: (ranges.get(script.url) || []).flatMap((n, i, all) => i % 2 ? [] : [{lineNumber: n, columnNumber: all[i + 1]}])}).catch(() => {});
    add("Debugger.setShouldBlackboxURL", async ({url, shouldBlackbox, caseSensitive, isRegex, sourceRanges}) => {
        const same = [...scripts.values()].filter((s) => s.url === url);
        if (sourceRanges?.length && shouldBlackbox) {
            ranges.set(url, sourceRanges);
            await Promise.all(same.map(hideRanges));
            return;
        }
        if (ranges.delete(url))
            await Promise.all(same.map(hideRanges));
        const key = `${isRegex ? "~" : "="}${url}`, text = isRegex ? url : `^${exactly(url)}$`;
        if (shouldBlackbox)
            hidden.set(key, caseSensitive ? text : `(?i:${text})`);
        else
            hidden.delete(key);
        await send("Debugger.setBlackboxPatterns", {patterns: [...hidden.values()]});
    });
    add("Debugger.setBlackboxBreakpointEvaluations", nothing);
    add("Debugger.setPauseForInternalScripts", nothing);

    // ----- Where it stops -----
    // This engine knows places and conditions. How often to let one pass, and what to do at each, is
    // done here: by what it is, `{condition, actions, autoContinue, ignoreCount}`.
    const doing = new Map, passed = new Map;
    const note = (key, options) => { passed.delete(key); if (options) doing.set(key, options); else doing.delete(key); };
    /// The breakpoints that are on what hears an event.
    const ears = new Map;
    Mako.listens = (breakpointId, what, options) => { note(breakpointId, options); if (what) ears.set(breakpointId, what); else ears.delete(breakpointId); };
    const wants = {exceptions: "none", asserts: false, statements: false, active: true};
    const stops = () => send("Debugger.setPauseOnExceptions", {state: wants.exceptions !== "none" ? wants.exceptions : wants.asserts ? "uncaught" : "none"});

    add("Debugger.setBreakpointByUrl", async ({lineNumber, url, urlRegex, columnNumber, options}) => {
        const {breakpointId, locations} = await send("Debugger.setBreakpointByUrl", {lineNumber, url, urlRegex, columnNumber, condition: options?.condition || ""});
        note(breakpointId, options);
        return {breakpointId, locations: locations.map(at)};
    });
    add("Debugger.setBreakpoint", async ({location, options}) => {
        const {breakpointId, actualLocation} = await send("Debugger.setBreakpoint", {location, condition: options?.condition || ""});
        note(breakpointId, options);
        return {breakpointId, actualLocation: at(actualLocation)};
    });
    add("Debugger.removeBreakpoint", ({breakpointId}) => { note(breakpointId); return send("Debugger.removeBreakpoint", {breakpointId}); });
    on("Debugger.breakpointResolved", ({breakpointId, location}) => say("Debugger.breakpointResolved", {breakpointId, location: at(location)}));
    add("Debugger.setBreakpointsActive", ({active}) => { wants.active = active; return send("Debugger.setBreakpointsActive", {active}); });
    add("Debugger.setPauseOnExceptions", ({state, options}) => { wants.exceptions = state; note("exceptions", options); return stops(); });
    add("Debugger.setPauseOnAssertions", ({enabled, options}) => { wants.asserts = enabled; note("asserts", options); return stops(); });
    add("Debugger.setPauseOnDebuggerStatements", ({enabled, options}) => { wants.statements = enabled; note("statements", options); });

    // By what happens in the page.
    add("DOMDebugger.setDOMBreakpoint", ({nodeId, type, options}) => { note(`dom ${nodeId} ${type}`, options); return send("DOMDebugger.setDOMBreakpoint", {nodeId, type}); });
    add("DOMDebugger.removeDOMBreakpoint", ({nodeId, type}) => { note(`dom ${nodeId} ${type}`); return send("DOMDebugger.removeDOMBreakpoint", {nodeId, type}); });
    const urls = [], events = [];
    const INSTRUMENTS = {"animation-frame": "requestAnimationFrame.callback", interval: "setInterval.callback", timeout: "setTimeout.callback"};
    const KINDS = {"requestAnimationFrame.callback": "animation-frame", "setInterval.callback": "interval", "setTimeout.callback": "timeout"};
    const REASONS = {"animation-frame": "AnimationFrame", interval: "Interval", timeout: "Timeout"};
    // A name told loosely is waited for among all events.
    const loose = (e) => e.isRegex || e.caseSensitive === false;
    const matches = (e, name) => e.isRegex ? new RegExp(e.eventName, e.caseSensitive === false ? "i" : "").test(name) : e.caseSensitive === false ? e.eventName.toLowerCase() === name.toLowerCase() : e.eventName === name;
    add("DOMDebugger.setEventBreakpoint", async ({breakpointType, eventName, caseSensitive, isRegex, options}) => {
        if (breakpointType !== "listener") {
            note(breakpointType, options);
            return send("DOMDebugger.setInstrumentationBreakpoint", {eventName: INSTRUMENTS[breakpointType]});
        }
        const it = {eventName, caseSensitive, isRegex, options, key: `event ${isRegex ? "~" : ""}${eventName}`};
        events.push(it);
        note(it.key, options);
        await send("DOMDebugger.setEventListenerBreakpoint", {eventName: loose(it) ? "*" : eventName});
    });
    add("DOMDebugger.removeEventBreakpoint", async ({breakpointType, eventName, isRegex}) => {
        if (breakpointType !== "listener") {
            note(breakpointType);
            return send("DOMDebugger.removeInstrumentationBreakpoint", {eventName: INSTRUMENTS[breakpointType]});
        }
        const n = events.findIndex((e) => e.eventName === eventName && !!e.isRegex === !!isRegex);
        if (n < 0)
            return;
        const [it] = events.splice(n, 1), asked = loose(it) ? "*" : eventName;
        note(it.key);
        if (!events.some((e) => (loose(e) ? "*" : e.eventName) === asked))
            await send("DOMDebugger.removeEventListenerBreakpoint", {eventName: asked});
    });
    // A pattern is waited for among all addresses.
    add("DOMDebugger.setURLBreakpoint", async ({url, isRegex, options}) => {
        urls.push({url, isRegex, key: `url ${isRegex ? "~" : ""}${url}`});
        note(urls.at(-1).key, options);
        await send("DOMDebugger.setXHRBreakpoint", {url: isRegex ? "" : url});
    });
    add("DOMDebugger.removeURLBreakpoint", async ({url, isRegex}) => {
        const n = urls.findIndex((u) => u.url === url && !!u.isRegex === !!isRegex);
        if (n < 0)
            return;
        note(urls.splice(n, 1)[0].key);
        if (!isRegex || !urls.some((u) => u.isRegex))
            await send("DOMDebugger.removeXHRBreakpoint", {url: isRegex ? "" : url});
    });

    // ----- Stopped -----
    let told = false, nudged = false, source = null, samples = 0, batches = 0;
    /// Whether the script stands at a `debugger` of its own.
    const atStatement = async ({scriptId, lineNumber, columnNumber = 0}) => {
        const script = scripts.get(scriptId);
        if (!script)
            return false;
        if (source?.scriptId !== scriptId)
            source = {scriptId, lines: (await send("Debugger.getScriptSource", {scriptId})).scriptSource?.split(/\r\n|[\r\n\u2028\u2029]/) || []};
        const line = lineNumber - script.startLine;
        return !!source.lines[line]?.slice(line ? columnNumber : columnNumber - script.startColumn).startsWith("debugger");
    };
    /// Why it stopped, in WebKit's words, and the key of what stopped it. `null` when nothing asked for it.
    const why = async ({reason, data = {}, hitBreakpoints = [], callFrames}) => {
        switch (reason) {
        case "XHR": {
            const it = urls.find((u) => u.isRegex ? new RegExp(u.url, "i").test(data.url) : data.url.includes(u.url));
            return it && {reason: "URL", data: {breakpointURL: it.url, url: data.url}, key: it.key};
        }
        case "DOM":
            return {reason: "DOM", data: {type: data.type, nodeId: data.nodeId, targetNodeId: data.targetNodeId, insertion: data.insertion}, key: `dom ${data.nodeId} ${data.type}`};
        case "EventListener": {
            const name = data.eventName.replace(/^\w+:/, ""), kind = KINDS[name];
            if (kind)
                return {reason: REASONS[kind], data: {eventName: name}, key: kind};
            const it = events.find((e) => matches(e, name));
            return it && {reason: "Listener", data: {eventName: name}, key: it.key};
        }
        case "exception":
        case "promiseRejection":
            return wants.exceptions === "none" ? null : {reason: "exception", data: Mako.value(data), key: "exceptions"};
        case "assert":
            return wants.asserts ? {reason: "assert", data: {}, key: "asserts"} : null;
        case "CSPViolation":
            return {reason: "CSPViolation", data: {directive: data.violatedDirective || data.violationType || ""}};
        }
        const ear = hitBreakpoints.find((id) => ears.has(id));
        if (ear)
            return {reason: "Listener", data: ears.get(ear), key: ear};
        if (hitBreakpoints.length)
            return {reason: "Breakpoint", data: {breakpointId: hitBreakpoints[0]}, key: hitBreakpoints[0]};
        if (nudged)
            return {reason: "PauseOnNextStatement"};
        if (reason !== "step" && callFrames.length && await atStatement(callFrames[0].location))
            return wants.statements && wants.active || stepping ? {reason: "DebuggerStatement", key: "statements"} : null;
        return {reason: "other"};
    };
    /// Does what is to be done at `key`. True when it goes on by itself.
    const act = async (key, frame) => {
        const options = doing.get(key);
        if (!options)
            return false;
        // Of a place the engine tried the condition; of the rest it is tried here.
        if (options.condition && frame && /^(dom|event|url) |^(exceptions|asserts|statements|animation-frame|interval|timeout)$/.test(key)) {
            const {result, exceptionDetails} = await send("Debugger.evaluateOnCallFrame", {callFrameId: frame.callFrameId, expression: `!!(${options.condition}\n)`, silent: true, returnByValue: true});
            if (!exceptionDetails && !result.value)
                return true;
        }
        const times = (passed.get(key) || 0) + 1;
        passed.set(key, times);
        if (times <= (options.ignoreCount || 0))
            return true;
        const batchId = ++batches;
        for (const action of options.actions || []) {
            const run = () => send("Debugger.evaluateOnCallFrame", {callFrameId: frame.callFrameId, expression: action.data || "", objectGroup: "breakpoint-actions", includeCommandLineAPI: true, generatePreview: action.type === "probe"});
            switch (action.type) {
            case "log": say("Console.messageAdded", {message: {source: "javascript", level: "log", type: "log", text: action.data || "", timestamp: Date.now() / 1000}}); break;
            case "sound": say("Debugger.playBreakpointActionSound", {breakpointActionId: action.id}); break;
            case "evaluate": await run().catch(() => {}); break;
            case "probe": {
                const {result, exceptionDetails} = await run();
                say("Debugger.didSampleProbe", {sample: {probeId: action.id, sampleId: ++samples, batchId, timestamp: performance.now() / 1000, payload: Mako.value(exceptionDetails?.exception || result)}});
            }
            }
        }
        return !!options.autoContinue;
    };
    const SCOPES = {global: "global", local: "closure", with: "with", closure: "closure", catch: "catch", block: "nestedLexical", script: "globalLexicalEnvironment", eval: "closure", module: "closure", "wasm-expression-stack": "closure"};
    const frame = (f) => {
        const kinds = f.scopeChain.map((s) => s.type), inside = kinds.includes("local") || kinds.includes("closure");
        return {
            callFrameId: f.callFrameId, functionName: f.functionName || (inside ? "" : kinds.includes("module") ? "module code" : kinds.includes("eval") ? "eval code" : "global code"), location: at(f.location),
            scopeChain: f.scopeChain.map((s) => ({object: Mako.value(s.object), type: SCOPES[s.type] || "closure", name: s.name, location: s.startLocation && at(s.startLocation)})),
            this: Mako.value(f.this), isTailDeleted: false,
        };
    };
    let stepping = false;
    on("Debugger.paused", async (p) => {
        const reason = await why(p).catch(() => ({reason: "other"}));
        const goes = !reason || reason.key && await act(reason.key, p.callFrames[0]).catch(() => false);
        calm();
        // On the way of a step it stays, as it does there.
        if (goes && !stepping)
            return send("Debugger.resume").catch(() => {});
        stepping = false;
        told = true;
        say("Debugger.paused", {callFrames: p.callFrames.map(frame), reason: reason?.reason || "other", data: reason?.data, asyncStackTrace: Mako.stack(p.asyncStackTrace)});
    });
    on("Debugger.resumed", () => {
        if (told)
            say("Debugger.resumed", {});
        told = false;
    });
    /// Whether the page is to stop at whatever runs next: that is to be something of its own.
    Mako.nudged = () => nudged;
    const calm = () => { if (nudged) { nudged = false; Mako.layout.came(); } };
    add("Debugger.pause", () => { nudged = true; return send("Debugger.pause"); });
    add("Debugger.resume", () => { stepping = false; return send("Debugger.resume"); });
    add("Debugger.continueUntilNextRunLoop", () => { stepping = false; return send("Debugger.resume"); });
    add("Debugger.continueToLocation", ({location}) => send("Debugger.continueToLocation", {location: at(location)}));
    // Safari's Step goes by expressions and Step Over by statements; this engine has one step for both.
    for (const [name, step] of [["stepNext", "stepOver"], ["stepOver", "stepOver"], ["stepInto", "stepInto"], ["stepOut", "stepOut"]])
        add(`Debugger.${name}`, () => { stepping = true; return send(`Debugger.${step}`); });
    add("Debugger.evaluateOnCallFrame", async (p) => {
        const {result, exceptionDetails: thrown} = await Mako.reaching(p.includeCommandLineAPI ? p.expression : "", undefined, () => send("Debugger.evaluateOnCallFrame", {
            callFrameId: p.callFrameId, expression: p.expression, objectGroup: p.objectGroup, includeCommandLineAPI: p.includeCommandLineAPI, silent: p.doNotPauseOnExceptionsAndMuteConsole, returnByValue: p.returnByValue, generatePreview: p.generatePreview,
        }));
        const said = {result: Mako.value(thrown?.exception || result), wasThrown: !!thrown};
        if (p.saveResult && !thrown)
            said.savedResultIndex = Mako.keep(said.result);
        return said;
    });
})();
