// The way to the inspected page: DevTools methods and events, carried by the host over WebView2's own
// interface. Nothing goes through the network.
"use strict";
var Mako = globalThis.Mako || {};
Mako.cdp = (() => {
    const waiting = new Map, ears = new Map;
    let last = 0;
    const host = globalThis.chrome?.webview;

    host?.addEventListener("message", ({data}) => {
        if ("cdp" in data) {
            const {resolve, reject, method} = waiting.get(data.cdp) || {};
            waiting.delete(data.cdp);
            if (!resolve)
                return;
            if ("error" in data)
                reject(new Error(data.detail?.error?.message || data.detail?.message || `${method}: ${data.error}`));
            else
                resolve(data.result);
        } else if (data.event) {
            for (const hear of ears.get(data.event) || [])
                hear(data.params, data.session);
        } else if (data.host)
            Mako.told?.(data);
    });

    return {
        tell(what) { host?.postMessage(what); },
        send(method, params = {}, session = "") {
            return new Promise((resolve, reject) => {
                const cdp = ++last;
                waiting.set(cdp, {resolve, reject, method});
                host.postMessage({cdp, method, params, session});
            });
        },
        on(event, hear) {
            if (!ears.has(event)) {
                ears.set(event, []);
                host?.postMessage({listen: event});
            }
            ears.get(event).push(hear);
        },
    };
})();
