// The network: what the page asks for, how it is answered, and what is put in its place.
"use strict";
(() => {
    const {send, on} = Mako.cdp, say = Mako.say, add = (name, run) => Mako.commands[name] = run;
    // Beacons come as pings here, and links that ping are few.
    const kind = (type) => type === "Ping" ? "Beacon" : Mako.kind(type);

    const asked = new Map; // by request: what is known of it
    const halfway = new Map;
    /// What scripts asked for: it is in no frame's list of files.
    Mako.fetched = new Map;
    on("Page.frameNavigated", ({frame}) => { if (!frame.parentId) Mako.fetched.clear(); });
    const know = (id) => { if (!asked.has(id)) asked.set(id, {waiting: null, size: 0}); return asked.get(id); };
    // A page that never ends asking is not remembered without end.
    const forget = () => { for (const kept of [asked, halfway, Mako.fetched]) while (kept.size > 5000) kept.delete(kept.keys().next().value); };

    const ms = (n) => n > 0 ? n : n === 0 ? 0.001 : undefined;
    const timing = (t) => t && {
        startTime: t.requestTime, fetchStart: t.requestTime, redirectStart: 0, redirectEnd: 0,
        domainLookupStart: ms(t.dnsStart), domainLookupEnd: ms(t.dnsEnd), connectStart: ms(t.connectStart), connectEnd: ms(t.connectEnd), secureConnectionStart: ms(t.sslStart),
        requestStart: ms(t.sendStart), responseStart: ms(t.receiveHeadersStart ?? t.receiveHeadersEnd), responseEnd: ms(t.receiveHeadersEnd),
    };
    const isAddress = (name) => /^[\d.]+$|:/.test(name);
    const security = ({securityDetails: s}) => s && {
        connection: {protocol: s.protocol, cipher: s.cipher},
        certificate: {subject: s.subjectName, validFrom: s.validFrom, validUntil: s.validTo, dnsNames: s.sanList.filter((n) => !isAddress(n)), ipAddresses: s.sanList.filter(isAddress)},
    };
    const source = (r, it) => r.fromServiceWorker ? "service-worker" : r.fromDiskCache ? "disk-cache" : it?.fromMemory || r.fromPrefetchCache ? "memory-cache" : "network";
    const response = (r, it, extra) => ({
        url: r.url, status: extra?.statusCode ?? r.status, statusText: r.statusText, headers: extra?.headers || r.headers, mimeType: r.mimeType, source: source(r, it),
        // Out of memory it still tells the times of when it was loaded.
        requestHeaders: it?.sent || r.requestHeaders, timing: source(r, it) === "memory-cache" ? undefined : timing(r.timing), security: security(r),
    });
    const request = (r) => ({url: r.url, method: r.method, headers: r.headers, postData: r.postData, referrerPolicy: r.referrerPolicy});
    const initiator = (i) => ({
        type: i.type === "script" || i.type === "parser" ? i.type : i.type === "preload" ? "parser" : "other", stackTrace: Mako.stack(i.stack), url: i.url, lineNumber: i.lineNumber === undefined ? undefined : i.lineNumber + 1,
    });
    const PRIORITY = {VeryLow: "low", Low: "low", Medium: "medium", High: "high", VeryHigh: "high"};
    const weight = (headers) => Object.entries(headers || {}).reduce((n, [name, value]) => n + name.length + String(value).length + 4, 0);

    // What the headers really were comes by itself, before or after. Until it has come, what follows waits.
    const later = (id, tell) => { const it = asked.get(id); it?.kept?.(); if (it?.waiting) it.waiting.push(tell); else tell(); };
    const loose = (it) => { const all = it.waiting; it.waiting = null; clearTimeout(it.clock); all?.forEach((tell) => tell()); };

    add("Network.enable", () => send("Network.enable", {maxPostDataSize: 1 << 20}));
    add("Network.disable", () => send("Network.disable"));
    let images = true, uncached = false;
    const recache = () => send("Network.setCacheDisabled", {cacheDisabled: uncached || !images});
    add("Network.setResourceCachingDisabled", ({disabled}) => { uncached = disabled; return recache(); });
    add("Network.setExtraHTTPHeaders", ({headers}) => send("Network.setExtraHTTPHeaders", {headers}));
    add("Network.setClearResourceDataOnNavigate", () => ({}));
    // One that was on its way when the inspector was opened is not kept with the others: the page has it.
    add("Network.getResponseBody", ({requestId}) => send("Network.getResponseBody", {requestId}).catch(async (error) => {
        const {frameId, url} = halfway.get(requestId) || {};
        if (!url)
            throw error;
        const {content, base64Encoded} = await send("Page.getResourceContent", {frameId, url});
        return {body: content, base64Encoded};
    }));
    // Bytes a second, and milliseconds; none is no limit.
    add("Network.setEmulatedConditions", ({bandwidth, latency}) => send("Network.emulateNetworkConditions", {offline: false, latency: latency || 0, downloadThroughput: bandwidth || -1, uploadThroughput: bandwidth || -1}));
    /// A file the page did not ask for, as a source map.
    add("Network.loadResource", async ({frameId, url}) => {
        const {resource} = await send("Network.loadNetworkResource", {frameId, url, options: {disableCache: false, includeCredentials: true}});
        if (!resource.success)
            throw new Error(resource.netErrorName || `HTTP ${resource.httpStatusCode}`);
        const bytes = [];
        for (let eof = false; !eof;) {
            const part = await send("IO.read", {handle: resource.stream, size: 1 << 20});
            bytes.push(part.base64Encoded ? Uint8Array.from(atob(part.data), (c) => c.charCodeAt(0)) : new TextEncoder().encode(part.data));
            eof = part.eof;
        }
        send("IO.close", {handle: resource.stream}).catch(() => {});
        const type = Object.entries(resource.headers || {}).find(([name]) => /^content-type$/i.test(name))?.[1] || "";
        return {content: await new Blob(bytes).text(), mimeType: type.split(";")[0].trim(), status: resource.httpStatusCode};
    });

    on("Network.requestWillBeSentExtraInfo", ({requestId, headers}) => { know(requestId).sent = headers; });
    on("Network.requestWillBeSent", (p) => {
        const it = know(p.requestId);
        // What the engine asks a server before the page may: Safari does not tell of it.
        it.hidden = p.type === "Preflight";
        if (it.hidden)
            return;
        forget();
        Object.assign(it, {priority: PRIORITY[p.request.initialPriority], posted: p.request.postData?.length || 0, method: p.request.method, path: p.request.url, size: 0, frameId: p.frameId, type: p.type});
        const tell = (late = 0) => later(p.requestId, () => say("Network.requestWillBeSent", {
            requestId: p.requestId, frameId: p.frameId || "", loaderId: p.loaderId, documentURL: p.documentURL, request: request(p.request), timestamp: p.timestamp + late, walltime: p.wallTime + late,
            initiator: initiator(p.initiator), redirectResponse: p.redirectResponse && response(p.redirectResponse, it), type: p.type && kind(p.type),
        }));
        // A page whose load is to be recorded waits for the recorder: it is told of as if asked for then.
        if (awaited && p.type === "Document" && !p.redirectResponse && isMain(p.frameId))
            it.kept = (now = p.timestamp) => { it.kept = undefined; tell(Math.max(0, now - p.timestamp)); };
        else
            tell();
    });
    on("Network.requestServedFromCache", ({requestId}) => { know(requestId).fromMemory = true; });
    on("Network.responseReceivedExtraInfo", (p) => {
        const it = know(p.requestId);
        it.extra = p;
        if (it.waiting)
            loose(it);
    });
    on("Network.responseReceived", (p) => {
        const it = know(p.requestId);
        if (it.hidden)
            return;
        it.response = p.response;
        if (!it.method)
            halfway.set(p.requestId, {frameId: p.frameId, url: p.response.url});
        const tell = () => say("Network.responseReceived", {requestId: p.requestId, frameId: p.frameId || "", loaderId: p.loaderId, timestamp: p.timestamp, type: kind(p.type), response: response(p.response, it, it.extra)});
        if (it.extra || !p.hasExtraInfo)
            return later(p.requestId, tell);
        (it.waiting ??= []).push(tell);
        it.clock = setTimeout(loose, 500, it);
    });
    on("Network.dataReceived", (p) => {
        const it = know(p.requestId);
        it.size += p.dataLength;
        if (!it.hidden)
            later(p.requestId, () => say("Network.dataReceived", {requestId: p.requestId, timestamp: p.timestamp, dataLength: p.dataLength, encodedDataLength: p.encodedDataLength}));
    });
    const metrics = (it, whole) => {
        const r = it.response;
        if (!r)
            return undefined;
        const sent = it.sent || r.requestHeaders, heads = Math.min(r.encodedDataLength || 0, whole), stored = source(r, it) !== "network";
        return {
            protocol: r.protocol, priority: it.priority, connectionIdentifier: r.connectionId ? String(r.connectionId) : undefined, remoteAddress: r.remoteIPAddress ? `${r.remoteIPAddress}:${r.remotePort}` : undefined,
            requestHeaders: sent, // One that was on its way when the inspector was opened: how it was asked was not heard.
            requestHeaderBytesSent: stored ? 0 : it.method && weight(sent) + it.method.length + it.path.length + 12, requestBodyBytesSent: it.posted,
            responseHeaderBytesReceived: heads, responseBodyBytesReceived: whole - heads, responseBodyDecodedSize: it.size,
            securityConnection: security(r)?.connection,
        };
    };
    on("Network.loadingFinished", (p) => {
        const it = know(p.requestId);
        if (it.hidden)
            return asked.delete(p.requestId);
        if (it.frameId && (it.type === "XHR" || it.type === "Fetch"))
            Mako.fetched.set(p.requestId, {frameId: it.frameId, url: it.path});
        later(p.requestId, () => {
            const heads = Object.entries(it.extra?.headers || it.response?.headers || {});
            say("Network.loadingFinished", {requestId: p.requestId, timestamp: p.timestamp, sourceMapURL: heads.find(([name]) => /^(x-)?sourcemap$/i.test(name))?.[1], metrics: metrics(it, Math.max(p.encodedDataLength, 0))});
            asked.delete(p.requestId);
        });
    });
    on("Network.loadingFailed", (p) => {
        const it = know(p.requestId);
        if (it.hidden)
            return asked.delete(p.requestId);
        later(p.requestId, () => {
            // A file the server does not have was loaded, for WebKit: what came of it is its answer.
            if (it.response?.status >= 400)
                say("Network.loadingFinished", {requestId: p.requestId, timestamp: p.timestamp, metrics: metrics(it, it.response.encodedDataLength || 0)});
            else
                say("Network.loadingFailed", {requestId: p.requestId, timestamp: p.timestamp, errorText: p.errorText || p.blockedReason || "", canceled: p.canceled});
            asked.delete(p.requestId);
        });
    });

    // Sockets.
    on("Network.webSocketCreated", ({requestId, url}) => say("Network.webSocketCreated", {requestId, url}));
    on("Network.webSocketWillSendHandshakeRequest", (p) => say("Network.webSocketWillSendHandshakeRequest", {requestId: p.requestId, timestamp: p.timestamp, walltime: p.wallTime, request: {headers: p.request.headers}}));
    on("Network.webSocketHandshakeResponseReceived", ({requestId, timestamp, response: r}) => say("Network.webSocketHandshakeResponseReceived", {requestId, timestamp, response: {status: r.status, statusText: r.statusText, headers: r.headers}}));
    for (const what of ["webSocketFrameReceived", "webSocketFrameSent"])
        on(`Network.${what}`, ({requestId, timestamp, response: r}) => say(`Network.${what}`, {requestId, timestamp, response: {opcode: r.opcode, mask: r.mask, payloadData: r.payloadData, payloadLength: r.opcode === 1 ? new TextEncoder().encode(r.payloadData).length : Math.floor(r.payloadData.replace(/=+$/, "").length * 3 / 4)}}));
    on("Network.webSocketFrameError", (p) => say("Network.webSocketFrameError", p));
    on("Network.webSocketClosed", (p) => say("Network.webSocketClosed", p));

    // What is put in place of what the page asks for, or of what it is answered.
    const caught = [], held = new Map;
    const pattern = ({url, caseSensitive, isRegex}) => new RegExp(isRegex ? url : `^${url.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}$`, caseSensitive === false ? "i" : "");
    let catches = false;
    let awaited = false;
    const isMain = (frameId) => frameId === WI.networkManager.mainFrame?.id;
    /// Holds the page's own request until `Mako.recorder` runs, or no longer does.
    Mako.awaited = (on) => { if (awaited !== on) { awaited = on; return recatch(); } };
    const recatch = () => {
        const patterns = catches ? [...new Set(caught.map((c) => c.stage))].map((stage) => ({urlPattern: "*", requestStage: stage === "request" ? "Request" : "Response"})) : [];
        if (!images)
            patterns.push({urlPattern: "*", resourceType: "Image", requestStage: "Request"});
        if (awaited)
            patterns.push({urlPattern: "*", resourceType: "Document", requestStage: "Request"});
        return patterns.length ? send("Fetch.enable", {patterns}) : send("Fetch.disable");
    };
    /// Pictures come, or do not. One that is at hand already would come without being asked for.
    Mako.images = (on) => { images = on; return Promise.all([recatch(), recache()]).then(() => ({})); };
    add("Network.setInterceptionEnabled", ({enabled}) => { catches = enabled; return recatch(); });
    add("Network.addInterception", (p) => { caught.push({...p, test: pattern(p)}); return recatch(); });
    add("Network.removeInterception", (p) => {
        const at = caught.findIndex((c) => c.url === p.url && c.stage === p.stage && !!c.isRegex === !!p.isRegex);
        if (at >= 0)
            caught.splice(at, 1);
        return recatch();
    });
    const list = (headers) => Object.entries(headers || {}).map(([name, value]) => ({name, value: String(value)}));
    const encoded = (text) => { const bytes = new TextEncoder().encode(text); let out = ""; for (let i = 0; i < bytes.length; i += 8192) out += String.fromCharCode(...bytes.subarray(i, i + 8192)); return btoa(out); };
    on("Fetch.requestPaused", async (p) => {
        const stage = p.responseStatusCode === undefined && !p.responseErrorReason ? "request" : "response", id = p.networkId || p.requestId;
        if (!images && p.resourceType === "Image" && stage === "request")
            return send("Fetch.failRequest", {requestId: p.requestId, errorReason: "BlockedByClient"}).catch(() => {});
        if (stage === "request" && p.resourceType === "Document" && awaited && isMain(p.frameId)) {
            // Whatever happens, the page is not kept from its load for long.
            const soon = (what, most) => Promise.race([what, new Promise((r) => setTimeout(r, most))]).catch(() => {});
            await soon(Mako.recorder.leaves(), 1500);
            asked.get(id)?.kept?.(await soon(Mako.recorder.now(), 200));
        }
        if (p.responseErrorReason || !caught.some((c) => c.stage === stage && c.test.test(p.request.url)))
            return send("Fetch.continueRequest", {requestId: p.requestId}).catch(() => {});
        held.set(id, p);
        if (stage === "request")
            say("Network.requestIntercepted", {requestId: id, request: request(p.request)});
        else {
            const headers = Object.fromEntries((p.responseHeaders || []).map((h) => [h.name, h.value])), type = Object.entries(headers).find(([name]) => /^content-type$/i.test(name))?.[1] || "";
            say("Network.responseIntercepted", {requestId: id, response: {url: p.request.url, status: p.responseStatusCode, statusText: p.responseStatusText || "", headers, mimeType: type.split(";")[0].trim(), source: "network"}});
        }
    });
    /// The one held as `requestId`, let go with `method`.
    const release = (requestId, method, params = {}) => {
        const it = held.get(requestId);
        held.delete(requestId);
        if (!it)
            throw new Error("Missing pending intercept request for given requestId");
        return send(`Fetch.${method}`, {requestId: it.requestId, ...params});
    };
    add("Network.interceptContinue", ({requestId}) => release(requestId, "continueRequest"));
    add("Network.interceptWithRequest", ({requestId, url, method, headers, postData}) => release(requestId, "continueRequest", {url, method, headers: headers && list(headers), postData}));
    const answered = ({requestId, content, base64Encoded, mimeType, status, statusText, headers}) => {
        const was = held.get(requestId), all = headers ? list(headers) : (was?.responseHeaders || []).filter((h) => !/^content-(encoding|length)$/i.test(h.name));
        if (mimeType && !all.some((h) => /^content-type$/i.test(h.name)))
            all.push({name: "Content-Type", value: mimeType});
        return release(requestId, "fulfillRequest", {responseCode: status || was?.responseStatusCode || 200, responsePhrase: statusText || undefined, responseHeaders: all, body: base64Encoded ? content : encoded(content)});
    };
    add("Network.interceptWithResponse", answered);
    add("Network.interceptRequestWithResponse", answered);
    const WHY = {General: "Failed", AccessControl: "AccessDenied", Cancellation: "Aborted", Timeout: "TimedOut"};
    add("Network.interceptRequestWithError", ({requestId, errorType}) => release(requestId, "failRequest", {errorReason: WHY[errorType] || "Failed"}));
})();
