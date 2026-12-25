// The page: its frames, files, scripts' worlds and values.
"use strict";
(() => {
    const {send, on} = Mako.cdp, say = Mako.say, add = (name, run) => Mako.commands[name] = run;
    const nothing = () => ({});

    add("Inspector.enable", nothing);
    add("Inspector.disable", nothing);
    add("Inspector.initialized", nothing);

    const KINDS = {Document: "Document", Stylesheet: "StyleSheet", Image: "Image", Font: "Font", Script: "Script", XHR: "XHR", Fetch: "Fetch", Ping: "Ping", WebSocket: "WebSocket", EventSource: "EventSource"};
    Mako.kind = (type) => KINDS[type] || "Other";
    const frame = (f) => ({id: f.id, parentId: f.parentId, loaderId: f.loaderId, name: f.name, url: f.url + (f.urlFragment || ""), securityOrigin: f.securityOrigin, mimeType: f.mimeType});
    const tree = (t) => ({
        frame: frame(t.frame),
        childFrames: t.childFrames?.map(tree),
        resources: (t.resources || []).filter((r) => r.url !== t.frame.url).map((r) => ({url: r.url, type: Mako.kind(r.type), mimeType: r.mimeType, failed: r.failed, canceled: r.canceled})),
    });
    add("Page.enable", async () => { await send("Page.enable"); Mako.preferences().catch(() => {}); });
    add("Page.disable", nothing);
    add("Page.reload", ({ignoreCache}) => send("Page.reload", {ignoreCache: !!ignoreCache}));
    add("Page.getResourceTree", async () => ({frameTree: tree((await send("Page.getResourceTree")).frameTree)}));
    // In the files of the page, and in what its scripts asked for by themselves.
    add("Page.searchInResources", async ({text: query, caseSensitive, isRegex}) => {
        const {frameTree} = await send("Page.getResourceTree"), files = [], how = {query, caseSensitive, isRegex};
        const walk = (tree) => {
            files.push({frameId: tree.frame.id, url: tree.frame.url});
            tree.resources.filter(({type}) => /^(Document|Stylesheet|Script|XHR|Fetch|Other)$/.test(type)).forEach(({url}) => files.push({frameId: tree.frame.id, url}));
            tree.childFrames?.forEach(walk);
        };
        walk(frameTree);
        const found = await Promise.all([
            ...files.map((file) => send("Page.searchInResource", {...file, ...how}).then(({result}) => ({...file, matchesCount: result.length}))),
            ...[...Mako.fetched].map(([requestId, file]) => send("Network.searchInResponseBody", {requestId, ...how}).then(({result}) => ({...file, requestId, matchesCount: result.length}))),
        ].map((one) => one.catch(() => ({matchesCount: 0}))));
        return {result: found.filter(({matchesCount}) => matchesCount)};
    });
    add("Page.searchInResource", ({frameId, url, query, caseSensitive, isRegex, requestId}) =>
        requestId ? send("Network.searchInResponseBody", {requestId, query, caseSensitive, isRegex}) : send("Page.searchInResource", {frameId, url, query, caseSensitive, isRegex}));
    add("Page.getResourceContent", ({frameId, url}) => send("Page.getResourceContent", {frameId, url}));
    on("Page.domContentEventFired", ({timestamp}) => say("Page.domContentEventFired", {timestamp}));
    on("Page.loadEventFired", ({timestamp}) => say("Page.loadEventFired", {timestamp}));
    on("Page.frameNavigated", (p) => { if (!p.frame.parentId) Mako.forget(); say("Page.frameNavigated", {frame: frame(p.frame)}); });
    on("Page.frameDetached", ({frameId, reason}) => reason !== "swap" && say("Page.frameDetached", {frameId}));

    // Values. The engines tell a value apart the same way, but for a few names.
    const SUBTYPES = {typedarray: "array", arraybuffer: undefined, dataview: undefined, webassemblymemory: undefined, wasmvalue: undefined, promise: undefined, generator: undefined, trustedtype: undefined};
    const subtype = (s) => s in SUBTYPES ? SUBTYPES[s] : s;
    // What this engine keeps inside, by WebKit's names. The rest WebKit does not tell.
    const INSIDE = {"[[PromiseState]]": "status", "[[PromiseResult]]": "result", "[[TargetFunction]]": "targetFunction", "[[BoundThis]]": "boundThis", "[[BoundArgs]]": "boundArgs", "[[Target]]": "target", "[[Handler]]": "handler", "[[PrimitiveValue]]": "value"};
    // This engine says how many there are in the name of a list, and where an error was in its text.
    const SIZED = new Set(["array", "map", "set", "weakmap", "weakset"]);
    const bare = (text, type) => SIZED.has(type) ? text?.replace(/\(\d+\)$/, "") : text;
    const many = (text) => Number(/\((\d+)\)$/.exec(text || "")?.[1] ?? NaN);
    /// An error's `stack`, as WebKit writes it: `name@address:line:column`, and no message.
    const stackText = (text) => text.split("\n").filter((l) => /^\s+at /.test(l)).map((l) => {
        const [, name = "", at] = /^\s+at (?:(?:async )?(.*?) \()?(.*?)\)?$/.exec(l);
        return `${name.replace(/^(?:async |new )|(?: \[as .*\])$/g, "").replace(/^<anonymous>$/, "")}@${/^(?:native|<anonymous>)/.test(at) ? "[native code]" : at}`;
    }).join("\n");
    const isStack = (text) => typeof text === "string" && /\n\s+at /.test(text);
    const message = (text) => text?.replace(/\n\s+at [^]*$/, "");
    Mako.message = message;
    const property = (x) => ({name: INSIDE[x.name] || x.name, isInternal: x.name in INSIDE || undefined, type: x.type, subtype: subtype(x.subtype), value: bare(x.value, subtype(x.subtype)), valuePreview: preview(x.valuePreview), size: SIZED.has(subtype(x.subtype)) ? many(x.value) || undefined : undefined});
    const preview = (p) => {
        if (!p)
            return p;
        const kind = subtype(p.subtype), size = SIZED.has(kind) ? many(p.description) : NaN;
        const said = {
            type: p.type, subtype: kind, description: kind === "error" ? message(p.description) : bare(p.description, kind), lossless: !p.overflow, overflow: p.overflow, size: Number.isNaN(size) ? undefined : size,
            properties: p.type !== "object" && p.type !== "function" ? undefined : p.properties.filter((x) => kind !== "error" || x.name !== "stack" && x.name !== "message").map(property), entries: p.entries?.map((e) => ({key: preview(e.key), value: preview(e.value)})),
        };
        const at = kind === "error" && /\n\s+at (?:.*\()?(.+?):(\d+):(\d+)\)?/.exec(p.description || "");
        if (at && !at[1].startsWith("<"))
            said.properties?.push({name: "line", type: "number", value: at[2]}, {name: "column", type: "number", value: at[3]}, {name: "sourceURL", type: "string", value: at[1]});
        return said;
    };
    Mako.value = (o) => {
        if (!o)
            return o;
        const kind = subtype(o.subtype), size = SIZED.has(kind) ? many(o.description) : NaN;
        const value = {type: o.type, subtype: kind, className: o.className, value: o.value, description: kind === "error" ? message(o.description) : bare(o.description, kind), objectId: o.objectId, preview: preview(o.preview)};
        if (o.unserializableValue) {
            value.description = o.unserializableValue;
            value.value = o.type === "number" ? Number(o.unserializableValue) : undefined;
        }
        if (!Number.isNaN(size))
            value.size = size;
        return value;
    };
    const answer = Mako.answer = ({result, exceptionDetails: thrown}) => ({result: Mako.value(thrown?.exception || result), wasThrown: !!thrown});

    // `$1`, `$2`… are kept here, as this engine has no such list: they are put in the page's reach for
    // as long as something that names them runs.
    const kept = [];
    let alias = "$", reaches = 0;
    const keep = (result) => {
        if (!result.objectId && result.type === "undefined")
            return undefined;
        const same = (k) => result.objectId ? k.objectId === result.objectId : !k.objectId && k.type === result.type && Object.is(k.value, result.value);
        const at = kept.findIndex(same);
        return at < 0 ? kept.push(result) : at + 1;
    };
    Mako.keep = keep;
    Mako.forget = () => { kept.length = 0; };
    const PUT = "function(names,...values){names.split(' ').forEach((n,i)=>{if(!(n in this))Object.defineProperty(this,n,{value:values[i],configurable:true,writable:true})})}";
    const TAKE = "function(names){names.split(' ').forEach((n)=>{delete this[n]})}";
    const argument = (k) => k.objectId ? {objectId: k.objectId} : k.type === "bigint" ? {unserializableValue: k.description} : k.type === "number" && !Number.isFinite(k.value) ? {unserializableValue: String(k.value)} : {value: k.value};
    /// Runs `run` with those of the kept values `expression` names in reach.
    const reaching = async (expression, contextId, run) => {
        const named = kept.map((value, i) => ({value, names: [`$${i + 1}`, `${alias}${i + 1}`]})).flatMap(({value, names}) => [...new Set(names)].filter((n) => expression.includes(n)).map((name) => ({name, value})));
        if (!named.length)
            return run();
        const group = {objectGroup: `mako-kept-${++reaches}`};
        const {result: all} = await send("Runtime.evaluate", {expression: "globalThis", contextId, ...group}), names = {value: named.map((n) => n.name).join(" ")};
        await send("Runtime.callFunctionOn", {objectId: all.objectId, functionDeclaration: PUT, arguments: [names, ...named.map((n) => argument(n.value))], silent: true});
        try {
            return await run();
        } finally {
            send("Runtime.callFunctionOn", {objectId: all.objectId, functionDeclaration: TAKE, arguments: [names], silent: true}).catch(() => {}).then(() => send("Runtime.releaseObjectGroup", group));
        }
    };
    Mako.reaching = reaching;
    const contexts = new Map;
    add("Runtime.enable", () => send("Runtime.enable"));
    add("Runtime.disable", nothing);
    on("Runtime.executionContextCreated", ({context: c}) => {
        // Ours.
        if (/^mako-/.test(c.name))
            return;
        contexts.set(c.id, c);
        const type = c.auxData?.isDefault ? "normal" : c.auxData?.type === "isolated" ? "user" : "internal";
        if (c.auxData?.frameId)
            say("Runtime.executionContextCreated", {context: {id: c.id, type, name: c.name, frameId: c.auxData.frameId}});
    });
    /// The page's own world in frame `frameId`.
    Mako.world = (frameId) => [...contexts.values()].find((c) => c.auxData?.isDefault && c.auxData.frameId === frameId)?.id;
    on("Runtime.executionContextDestroyed", ({executionContextId}) => contexts.delete(executionContextId));
    on("Runtime.executionContextsCleared", () => contexts.clear());
    add("Runtime.evaluate", async (p) => {
        const said = answer(await reaching(p.includeCommandLineAPI ? p.expression : "", p.contextId, () => send("Runtime.evaluate", {
            expression: p.expression, objectGroup: p.objectGroup, includeCommandLineAPI: p.includeCommandLineAPI, silent: p.doNotPauseOnExceptionsAndMuteConsole,
            contextId: p.contextId, returnByValue: p.returnByValue, generatePreview: p.generatePreview, userGesture: p.emulateUserGesture, replMode: p.includeCommandLineAPI,
        })));
        if (p.saveResult && !said.wasThrown)
            said.savedResultIndex = keep(said.result);
        return said;
    });
    add("Runtime.saveResult", async ({value: v, contextId}) => {
        // Told by its number in the engine or by itself; what it is comes with the first kind only.
        if (v.objectId)
            return {savedResultIndex: keep({type: "object", objectId: v.objectId})};
        const {result} = await send("Runtime.callFunctionOn", {functionDeclaration: "function(v){return v}", arguments: [v], executionContextId: contextId || [...contexts.keys()][0]});
        return {savedResultIndex: keep(Mako.value(result))};
    });
    add("Runtime.setSavedResultAlias", ({alias: to}) => { alias = to || "$"; });
    add("Runtime.getPreview", async ({objectId}) => ({preview: preview((await send("Runtime.callFunctionOn", {objectId, functionDeclaration: "function(){return this}", generatePreview: true, silent: true})).result.preview)}));
    // The entries of a map or a set, or what an iterator has yet to give.
    const ENTRIES = "function(from,most){return Array.from(this).slice(from,most?from+most:undefined).flatMap((e)=>'key' in e?[true,e.key,e.value]:[false,undefined,'value' in e?e.value:e])}";
    add("Runtime.getCollectionEntries", async ({objectId, objectGroup, fetchStart = 0, fetchCount = 0}) => {
        const {internalProperties = []} = await send("Runtime.getProperties", {objectId, ownProperties: true});
        const list = internalProperties.find((x) => x.name === "[[Entries]]")?.value;
        if (!list)
            return {entries: []};
        const {result} = await send("Runtime.callFunctionOn", {objectId: list.objectId, functionDeclaration: ENTRIES, arguments: [{value: fetchStart}, {value: fetchCount}], objectGroup, silent: true});
        const flat = (await send("Runtime.getProperties", {objectId: result.objectId, ownProperties: true, generatePreview: true})).result.filter((x) => /^\d+$/.test(x.name));
        const entries = [];
        for (let i = 0; i < flat.length; i += 3)
            entries.push(flat[i].value.value ? {key: Mako.value(flat[i + 1].value), value: Mako.value(flat[i + 2].value)} : {value: Mako.value(flat[i + 2].value)});
        return {entries};
    });
    // `inspect()` and `copy()` in the Console.
    on("Runtime.inspectRequested", async ({object, hints}) => {
        if (!hints.copyToClipboard)
            return say("Inspector.inspect", {object: Mako.value(object), hints});
        const text = object.objectId ? (await send("Runtime.callFunctionOn", {objectId: object.objectId, functionDeclaration: "function(){return this instanceof Node?this.outerHTML??this.textContent:typeof this==='function'?String(this):JSON.stringify(this,null,2)}", returnByValue: true, silent: true})).result.value : object.unserializableValue ?? object.value;
        InspectorFrontendHost.copyText(String(text));
    });
    add("Runtime.awaitPromise", async ({promiseObjectId, returnByValue, generatePreview}) => answer(await send("Runtime.awaitPromise", {promiseObjectId, returnByValue, generatePreview})));
    add("Runtime.callFunctionOn", async (p) => answer(await send("Runtime.callFunctionOn", {
        objectId: p.objectId, functionDeclaration: p.functionDeclaration, arguments: p.arguments, silent: p.doNotPauseOnExceptionsAndMuteConsole,
        returnByValue: p.returnByValue, generatePreview: p.generatePreview, userGesture: p.emulateUserGesture, awaitPromise: p.awaitPromise,
    })));
    const described = (x) => ({...x, value: x.name === "stack" && isStack(x.value?.value) ? {type: "string", value: stackText(x.value.value)} : Mako.value(x.value), get: Mako.value(x.get), set: Mako.value(x.set), symbol: Mako.value(x.symbol)});
    const properties = async ({objectId, ownProperties, generatePreview, fetchStart, fetchCount}) => {
        const said = await send("Runtime.getProperties", {objectId, ownProperties, generatePreview}), inside = said.internalProperties || [];
        let list = said.result.map(described);
        if (fetchCount)
            list = list.slice(fetchStart || 0, (fetchStart || 0) + fetchCount);
        const prototype = inside.find((x) => x.name === "[[Prototype]]")?.value;
        if (prototype && prototype.subtype !== "null" && !list.some((x) => x.name === "__proto__"))
            list.push({name: "__proto__", value: Mako.value(prototype), writable: true, configurable: true, enumerable: false, isOwn: true});
        return {properties: list, internalProperties: inside.filter((x) => x.name in INSIDE).map((x) => ({name: INSIDE[x.name], value: Mako.value(x.value)}))};
    };
    add("Runtime.getProperties", properties);
    add("Runtime.getDisplayableProperties", (p) => properties({...p, ownProperties: true}));
    add("Runtime.releaseObject", ({objectId}) => send("Runtime.releaseObject", {objectId}));
    add("Runtime.releaseObjectGroup", ({objectGroup}) => { if (objectGroup === "console") Mako.forget(); return send("Runtime.releaseObjectGroup", {objectGroup}); });
    add("Runtime.parse", async ({source}) => {
        const {exceptionDetails: e} = await send("Runtime.compileScript", {expression: source, sourceURL: "", persistScript: false});
        if (!e)
            return {result: "none"};
        const text = e.exception?.description || e.text;
        return {result: /Unexpected end of input|missing \)|Unterminated template/.test(text) ? "recoverable" : "irrecoverable", message: text};
    });
})();
