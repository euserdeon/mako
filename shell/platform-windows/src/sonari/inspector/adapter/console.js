// The Console: what the page writes, its errors, and what the engine has to say of it.
"use strict";
(() => {
    const {send, on} = Mako.cdp, say = Mako.say, add = (name, run) => Mako.commands[name] = run;
    let heard = false, clears = true, last = null, early = [];

    const frames = (stack) => stack && {
        callFrames: stack.callFrames.map((f) => ({functionName: f.functionName, url: f.url, scriptId: f.scriptId, lineNumber: f.lineNumber + 1, columnNumber: f.columnNumber})),
        topCallFrameIsBoundary: !!stack.description || undefined,
        parentStackTrace: frames(stack.parent),
    };
    Mako.stack = frames;

    // The same thing again is counted, not repeated, but for groups.
    const plain = (parameters = []) => parameters.every((p) => !p.objectId) && JSON.stringify(parameters);
    const tell = (message) => {
        if (!heard)
            return early.push(message);
        const same = plain(message.parameters), key = same !== false && !/Group/.test(message.type) &&
            [message.source, message.level, message.type, message.text, message.url, message.line, message.column, same].join("\u0001");
        if (key && last?.key === key)
            return say("Console.messageRepeatCountUpdated", {count: ++last.count, timestamp: message.timestamp});
        last = {key, count: 1};
        say("Console.messageAdded", {message: {repeatCount: 1, ...message}});
    };
    const cleared = (reason) => { last = null; if (heard) say("Console.messagesCleared", {reason}); else early = []; };
    // The engine tells the time in milliseconds of 1970, WebKit in seconds.
    const at = (stack, timestamp) => {
        const top = stack?.callFrames[0];
        return {url: top?.url, line: top ? top.lineNumber + 1 : 0, column: top ? top.columnNumber + 1 : 0, stackTrace: frames(stack), timestamp: timestamp / 1000};
    };

    const LEVELS = {debug: "debug", info: "info", error: "error", warning: "warning", assert: "error", count: "debug", timeEnd: "debug"};
    const TYPES = {dir: "dir", dirxml: "dirxml", table: "table", trace: "trace", startGroup: "startGroup", startGroupCollapsed: "startGroupCollapsed", endGroup: "endGroup", assert: "assert", timeEnd: "timing", profile: "profile", profileEnd: "profileEnd"};
    on("Runtime.consoleAPICalled", ({type, args, stackTrace, timestamp, context}) => {
        if (type === "clear")
            return clears && cleared("console-api");
        let parameters = args.map(Mako.value);
        // Called with nothing, this engine says the call's own name.
        const own = {assert: "console.assert", trace: "console.trace", startGroup: "console.group", startGroupCollapsed: "console.groupCollapsed", endGroup: "console.groupEnd"}[type];
        if (own && args.length === 1 && args[0].value === own)
            parameters = [];
        const first = args[0], text = !parameters.length ? "" : first.type === "string" ? first.value : first.description ?? String(first.value);
        // These are one text, not values.
        if (type === "count" || type === "timeEnd")
            parameters = undefined;
        tell({source: "console-api", level: LEVELS[type] || "log", type: TYPES[type] || "log", text, parameters: parameters?.length ? parameters : undefined, ...at(stackTrace, timestamp)});
    });

    on("Runtime.exceptionThrown", ({timestamp, exceptionDetails: e}) => {
        const what = e.exception, said = what?.subtype === "error" ? Mako.message(what.description || "") : what ? what.description ?? String(what.value) : e.text;
        const top = e.stackTrace?.callFrames[0], from = {url: e.url || top?.url, line: e.lineNumber + 1, column: e.columnNumber + 1, stackTrace: frames(e.stackTrace), timestamp: timestamp / 1000};
        tell({source: "javascript", level: "error", type: "log", text: (/in promise/.test(e.text) ? "Unhandled Promise Rejection: " : "") + said, ...from});
    });

    const SOURCES = {xml: "xml", javascript: "javascript", network: "network", storage: "storage", rendering: "rendering", security: "security", worker: "other", deprecation: "other", violation: "other", intervention: "other", recommendation: "other"};
    on("Log.entryAdded", ({entry: e}) => tell({
        source: SOURCES[e.source] || "other", level: e.level === "verbose" ? "debug" : e.level, type: "log", text: e.text, networkRequestId: e.networkRequestId, parameters: e.args?.map(Mako.value),
        ...at(e.stackTrace, e.timestamp), url: e.url, line: e.lineNumber === undefined ? 0 : e.lineNumber + 1, column: e.lineNumber === undefined ? 0 : 1,
    }));
    on("Runtime.executionContextsCleared", () => cleared("main-frame-navigation"));

    // What was written before is told once the inspector asks: right after it knows the page's files.
    add("Console.enable", async () => {
        await send("Log.enable");
        heard = true;
        early.splice(0).forEach(tell);
    });
    add("Console.disable", () => { heard = false; });
    add("Console.clearMessages", async () => {
        Mako.forget?.();
        await Promise.all([send("Runtime.discardConsoleEntries"), send("Log.clear")]);
        cleared("frontend");
    });
    add("Console.setConsoleClearAPIEnabled", ({enable}) => { clears = enable; });
})();
