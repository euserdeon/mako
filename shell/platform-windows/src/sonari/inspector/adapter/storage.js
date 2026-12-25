// What a page keeps: its cookies, its storage and its databases. And what of it is turned off.
"use strict";
(() => {
    const {send, on} = Mako.cdp, say = Mako.say, add = (name, run) => Mako.commands[name] = run;

    // A page's storage is told by its origin: this engine also has it by a key of its own.
    const ours = (id) => ({securityOrigin: id.securityOrigin || (id.storageKey || "").replace(/\/(\^.*)?$/, ""), isLocalStorage: id.isLocalStorage});
    add("DOMStorage.enable", () => send("DOMStorage.enable"));
    add("DOMStorage.disable", () => send("DOMStorage.disable"));
    for (const name of ["getDOMStorageItems", "setDOMStorageItem", "removeDOMStorageItem"])
        add(`DOMStorage.${name}`, (p) => send(`DOMStorage.${name}`, p));
    add("DOMStorage.clearDOMStorageItems", ({storageId}) => send("DOMStorage.clear", {storageId}));
    for (const name of ["domStorageItemsCleared", "domStorageItemRemoved", "domStorageItemAdded", "domStorageItemUpdated"])
        on(`DOMStorage.${name}`, (p) => say(`DOMStorage.${name}`, {...p, storageId: ours(p.storageId)}));

    add("IndexedDB.enable", () => send("IndexedDB.enable"));
    add("IndexedDB.disable", () => send("IndexedDB.disable"));
    add("IndexedDB.requestDatabaseNames", ({securityOrigin}) => send("IndexedDB.requestDatabaseNames", {securityOrigin}));
    add("IndexedDB.requestDatabase", ({securityOrigin, databaseName}) => send("IndexedDB.requestDatabase", {securityOrigin, databaseName}));
    add("IndexedDB.requestData", async ({indexName, ...p}) => {
        const {objectStoreDataEntries, hasMore} = await send("IndexedDB.requestData", {...p, ...indexName && {indexName}});
        return {objectStoreDataEntries: objectStoreDataEntries.map(({key, primaryKey, value}) => ({key: Mako.value(key), primaryKey: Mako.value(primaryKey), value: Mako.value(value)})), hasMore};
    });
    add("IndexedDB.clearObjectStore", (p) => send("IndexedDB.clearObjectStore", p));

    // Those the page and its files are sent, and no other of the browser's.
    add("Page.getCookies", async () => {
        const urls = new Set([...Mako.fetched.values()].map(({url}) => url));
        const walk = (tree) => { [tree.frame, ...tree.resources].forEach(({url}) => urls.add(url)); tree.childFrames?.forEach(walk); };
        walk((await send("Page.getResourceTree")).frameTree);
        const {cookies} = await send("Network.getCookies", {urls: [...urls].filter((url) => /^(https?|wss?):/.test(url))});
        return {cookies: cookies.map((c) => ({
            name: c.name, value: c.value, domain: c.domain, path: c.path, expires: c.session ? 0 : c.expires * 1000, session: c.session, httpOnly: c.httpOnly, secure: c.secure,
            sameSite: c.sameSite || "None", partitionKey: c.partitionKey?.topLevelSite ?? undefined,
        }))};
    });
    add("Page.setCookie", async ({cookie: c}) => {
        const wide = c.domain.startsWith(".");
        const {success} = await send("Network.setCookie", {
            name: c.name, value: c.value, url: `${c.secure ? "https" : "http"}://${wide ? c.domain.slice(1) : c.domain}${c.path || "/"}`, domain: wide ? c.domain : undefined, path: c.path,
            expires: c.session || !c.expires ? undefined : c.expires / 1000, httpOnly: c.httpOnly, secure: c.secure, sameSite: c.sameSite === "None" && !c.secure ? undefined : c.sameSite,
        });
        if (success === false)
            throw new Error("The cookie was refused");
    });
    add("Page.deleteCookie", ({cookieName, url}) => send("Network.deleteCookies", {name: cookieName, url}));

    // The browser it says it is, and what is turned off for the page.
    add("Page.overrideUserAgent", ({value}) => send("Emulation.setUserAgentOverride", {userAgent: value || ""}));
    // Each style sheet is turned off as it comes, from a world the page does not see.
    const WORLD = "mako-styles", STYLES = `(() => {
        const off = new Set, turn = () => { for (const s of [...document.styleSheets, ...document.adoptedStyleSheets]) if (!s.disabled) { s.disabled = true; off.add(s); } };
        const watch = new MutationObserver(turn);
        watch.observe(document, {childList: true, subtree: true});
        addEventListener("load", turn, true);
        turn();
        addEventListener("mako-styles", () => makoStyles());
        globalThis.makoStyles = () => { watch.disconnect(); removeEventListener("load", turn, true); for (const s of off) s.disabled = false; off.clear(); };
    })()`;
    let styles = null;
    const TURNS = Mako.turns = {
        ShowDebugBorders: (show) => send("Overlay.setShowDebugBorders", {show}),
        ShowRepaintCounter: () => ({}),
        ScriptEnabled: (on) => send("Emulation.setScriptExecutionDisabled", {value: !on}),
        ImagesEnabled: (on) => Mako.images(on),
        AuthorAndUserStylesEnabled: async (on) => {
            if (on === !styles)
                return;
            if (!on) {
                styles = (await send("Page.addScriptToEvaluateOnNewDocument", {source: STYLES, worldName: WORLD, runImmediately: true})).identifier;
                return;
            }
            send("Page.removeScriptToEvaluateOnNewDocument", {identifier: styles}).catch(() => {});
            styles = null;
            const frames = [], walk = (tree) => { frames.push(tree.frame.id); tree.childFrames?.forEach(walk); };
            walk((await send("Page.getResourceTree")).frameTree);
            await Promise.all(frames.map(async (frameId) => {
                const {executionContextId: contextId} = await send("Page.createIsolatedWorld", {frameId, worldName: WORLD});
                await send("Runtime.evaluate", {expression: "globalThis.makoStyles?.()", contextId, silent: true});
            }).map((one) => one.catch(() => {})));
        },
    };
    /// With no value, what it is by itself.
    add("Page.overrideSetting", ({setting, value}) => TURNS[setting](value ?? !/^Show/.test(setting)));

    // What runs before any script of the page.
    let first = null;
    add("Page.setBootstrapScript", async ({source}) => {
        if (first)
            await send("Page.removeScriptToEvaluateOnNewDocument", {identifier: first});
        first = source ? (await send("Page.addScriptToEvaluateOnNewDocument", {source: `${source}\n//# sourceURL=${WI.NetworkManager.bootstrapScriptURL}`})).identifier : null;
    });
})();
