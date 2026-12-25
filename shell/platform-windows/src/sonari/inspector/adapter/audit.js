// The checks of the Audit tab run in the page, handed the same object WebKit hands them. What it is
// asked there it has to answer at once, so what a check may ask is brought to the page before it runs.
"use strict";
/// What a screen reader calls an element, in WebKit's words.
Mako.role = (ax, tag, explicit) => {
    if (/^(TBODY|THEAD|TFOOT)$/.test(tag) && !explicit)
        return "rowgroup";
    if (ax.role?.type !== "role")
        return {Date: "textbox", DisclosureTriangle: "button"}[ax.role?.value] || "";
    if (ax.role.value === "generic" || ax.role.value === "none" && ax.ignoredReasons?.some((r) => r.name === "uninteresting"))
        return explicit && ax.role.value === "generic" ? "generic" : "";
    return tag === "SELECT" && ax.role.value === "combobox" ? "button" : ax.role.value;
};
(() => {
    const {send} = Mako.cdp, add = (name, run) => Mako.commands[name] = run;
    const GROUP = "mako-audit";
    let handed;

    const MAKE = `function() {
        const said = {}, of = {}, files = new Map;
        let active = true, moved = true;
        const eyes = new MutationObserver(() => { moved = true; });
        eyes.observe(document, {subtree: true, childList: true, attributes: true, characterData: true});
        const now = (run) => (...given) => {
            if (!active) throw new DOMException("Cannot be called outside of a Web Inspector Audit", "NotAllowedError");
            return run(...given);
        };
        const about = (what, run) => now((node, ...more) => {
            if (!(node instanceof Node)) throw new TypeError("Argument 1 ('node') to " + what + " must be an instance of Node");
            return run(node, ...more);
        });
        const nodes = (which) => about("InspectorAuditAccessibilityObject." + which[0], (node) => said.spoken?.get(node)?.[which[1]]?.map((at) => said.nodes[at]) ?? null);
        const node = (which) => about("InspectorAuditAccessibilityObject." + which[0], (node) => said.nodes?.[said.spoken?.get(node)?.[which[1]]] ?? null);
        const known = (name) => name === "img" ? "image" : name;
        const audit = {
            Version: 4,
            Accessibility: {
                getElementsByComputedRole: now((role, inside) => {
                    const from = inside?.querySelectorAll ? inside : document;
                    return [...from.querySelectorAll("*")].filter((e) => said.spoken?.get(e)?.is.role === known(String(role)));
                }),
                getActiveDescendant: node(["getActiveDescendant", "active"]),
                getChildNodes: nodes(["getChildNodes", "children"]),
                getComputedProperties: about("InspectorAuditAccessibilityObject.getComputedProperties", (node) => { const one = said.spoken?.get(node); return one ? structuredClone(one.is) : null; }),
                getControlledNodes: nodes(["getControlledNodes", "controls"]),
                getFlowedNodes: nodes(["getFlowedNodes", "flows"]),
                getMouseEventNode: about("InspectorAuditAccessibilityObject.getMouseEventNode", (node) => {
                    for (let e = node; e; e = e.parentNode)
                        if (e instanceof Element && ["click", "mousedown", "mouseup"].some((type) => said.heard?.get(e)?.includes(type))) return e;
                    return null;
                }),
                getOwnedNodes: nodes(["getOwnedNodes", "owns"]),
                getParentNode: node(["getParentNode", "parent"]),
                getSelectedChildNodes: nodes(["getSelectedChildNodes", "chosen"]),
            },
            DOM: {
                hasEventListeners: about("InspectorAuditDOMObject.hasEventListeners", (node, type) => { const all = said.heard?.get(node) || []; return type === undefined ? all.length > 0 : all.includes(String(type)); }),
                simulateUserInteraction: now((run) => { run(); }),
            },
            Resources: {
                getResources: now(() => (said.files || []).map(([id, url, mimeType]) => ({id, url, mimeType}))),
                getResourceContent: now((id) => {
                    const one = files.get(String(id));
                    if (!one) throw new DOMException((said.files || []).some((f) => f[0] === String(id)) ? "Missing content of frame for given url" : "Unknown identifier " + id, "NotFoundError");
                    return {data: one[0], base64Encoded: one[1]};
                }),
            },
        };
        return {audit, end() { active = false; eyes.disconnect(); },
            // Whether the page is another than the one last told of.
            stale(what) { if (eyes.takeRecords().length) moved = true; if (moved) { moved = false; for (const k in of) delete of[k]; } return !of[what]; },
            // Every node the engine counted, in the order of the document; it leaves blank text out.
            tell(names, order, spoken, heard) {
                const walk = document.createTreeWalker(document, NodeFilter.SHOW_ALL), all = [];
                let at = walk.root;
                for (const name of order) {
                    while (at && at.nodeName !== names[name]) at = walk.nextNode();
                    all.push(at);
                    at = at && walk.nextNode();
                }
                said.nodes = all;
                if (spoken) { said.spoken = new Map(spoken.map(([i, one]) => [all[i], one])); of.spoken = true; }
                if (heard) { said.heard = new Map(heard.map(([i, types]) => [all[i], types])); of.heard = true; }
                eyes.takeRecords();
            },
            files(list, contents) { said.files = list; for (const [id, ...one] of contents) files.set(id, one); }};
    }`;
    const call = async (name, ...given) => (await send("Runtime.callFunctionOn", {objectId: handed, silent: true, returnByValue: true, arguments: [{value: name}, ...given.map((value) => ({value}))], functionDeclaration: "function(name,...given){return this[name](...given)}"})).result.value;

    /// The nodes of the main document in its order, by the engine's number, and what each is.
    const looked = async () => {
        const {documents: [{nodes: n}], strings} = await send("DOMSnapshot.captureSnapshot", {computedStyles: []});
        const inside = new Set(n.shadowRootType?.index), pseudo = new Set(n.pseudoType?.index), out = new Set, at = new Map, order = [], names = [], known = new Map;
        n.nodeType.forEach((type, i) => {
            const up = n.parentIndex[i];
            if (inside.has(i) || pseudo.has(i) || out.has(up) || strings[n.nodeName[up]] === "TEMPLATE")
                return out.add(i);
            const name = strings[n.nodeName[i]], attributes = {};
            for (let a = 0; a < (n.attributes[i]?.length || 0); a += 2)
                attributes[strings[n.attributes[i][a]]] = strings[n.attributes[i][a + 1]];
            if (!known.has(name)) known.set(name, names.push(name) - 1);
            at.set(n.backendNodeId[i], {i: order.push(known.get(name)) - 1, name, attributes});
        });
        return {names, order, at};
    };

    const spoken = async (at) => {
        const {nodes} = await send("Accessibility.getFullAXTree"), byId = new Map(nodes.map((n) => [n.nodeId, n])), said = [];
        const drawn = (n) => !n.ignoredReasons?.some((r) => /notRendered|notVisible/.test(r.name));
        const placed = (n) => at.get(n?.backendDOMNodeId);
        const inside = (n) => (n.childIds || []).map((id) => byId.get(id)).filter(Boolean).flatMap((c) => !c.ignored && placed(c) ? [c] : inside(c));
        for (const n of nodes) {
            const own = placed(n);
            if (!own || !drawn(n))
                continue;
            const has = new Map((n.properties || []).map((p) => [p.name, p.value])), role = Mako.role(n, own.name, own.attributes.role);
            const flag = (name) => has.has(name) ? String(has.get(name).value) === "true" : undefined;
            const related = (name) => (has.get(name)?.relatedNodes || []).map((r) => at.get(r.backendDOMNodeId)?.i).filter((i) => i !== undefined);
            const current = own.attributes["aria-current"]?.toLowerCase(), level = has.get("level")?.value || 0, live = has.get("live")?.value;
            let busy = n, up = byId.get(n.parentId);
            while (busy && !busy.properties?.some((p) => p.name === "busy" && String(p.value.value) === "true"))
                busy = byId.get(busy.parentId);
            while (up && (up.ignored || !placed(up)))
                up = byId.get(up.parentId);
            const hidden = !!n.ignoredReasons?.some((r) => /ariaHidden/.test(r.name)), children = inside(n);
            const is = {
                busy: !!busy, checked: has.has("checked") ? String(has.get("checked").value) : undefined,
                currentState: !current || current === "false" ? "false" : /^(page|step|location|date|time)$/.test(current) ? current : "true",
                disabled: !!flag("disabled"), expanded: flag("expanded"), focused: has.has("focusable") ? !!flag("focused") : undefined,
                headingLevel: role === "heading" ? level : 0, hidden, hierarchicalLevel: role === "heading" ? 0 : level,
                ignored: !!n.ignored, ignoredByDefault: !!n.ignored && !hidden && !n.ignoredReasons?.some((r) => /presentational/.test(r.name)),
                invalidStatus: String(has.get("invalid")?.value ?? "false"), isPopUpButton: own.name === "SELECT" && role === "button" || has.has("hasPopup") && has.get("hasPopup").value !== "false",
                label: n.name?.value || "", liveRegionAtomic: live ? !!flag("atomic") : undefined, liveRegionStatus: live || undefined,
                liveRegionRelevant: live ? String(has.get("relevant")?.value || "additions text").replace(/\ball\b/, "additions removals text").split(/\s+/) : undefined,
                pressed: !!flag("pressed"), readonly: /^(textbox|searchbox)$/.test(role) ? !!flag("readonly") : undefined, required: flag("required"), role, selected: !!flag("selected"),
            };
            said.push([own.i, {
                is: Object.fromEntries(Object.entries(is).filter(([, v]) => v !== undefined)), children: children.map((c) => placed(c).i), parent: placed(up)?.i,
                active: related("activedescendant")[0], controls: related("controls"), flows: related("flowto"), owns: own.attributes["aria-owns"] ? related("owns") : undefined,
                chosen: children.filter((c) => c.properties?.some((p) => p.name === "selected" && p.value.value === true)).map((c) => placed(c).i),
            }]);
        }
        return said;
    };
    const heard = async (at) => {
        const {result} = await send("Runtime.evaluate", {expression: "document", objectGroup: GROUP}), said = new Map;
        for (const l of (await send("DOMDebugger.getEventListeners", {objectId: result.objectId, depth: -1, pierce: false})).listeners) {
            const own = at.get(l.backendNodeId);
            if (own) said.set(own.i, [...said.get(own.i) || [], l.type]);
        }
        return [...said];
    };
    const files = async (contents) => {
        const {frameTree: {frame, resources}} = await send("Page.getResourceTree"), list = [frame, ...resources.filter((r) => r.url !== frame.url)].map((r, i) => [String(i + 1), r.url, r.mimeType]), told = [];
        if (contents)
            for (const [id, url] of list) {
                const one = await send("Page.getResourceContent", {frameId: frame.id, url}).catch(() => {});
                if (one) told.push([id, one.content, one.base64Encoded]);
            }
        await call("files", list, told);
    };

    add("Audit.setup", async () => {
        if (handed)
            throw new Error("Must call teardown before calling setup again");
        const {result} = await send("Runtime.evaluate", {expression: `(${MAKE})()`, objectGroup: GROUP, silent: true});
        handed = result.objectId;
    });
    add("Audit.run", async ({test}) => {
        const wants = {spoken: /\bAccessibility\b/.test(test), heard: /\b(hasEventListeners|getMouseEventNode)\b/.test(test)};
        if (handed) {
            for (const what in wants)
                wants[what] &&= await call("stale", what);
            if (wants.spoken || wants.heard) {
                const {names, order, at} = await looked();
                await call("tell", names, order, wants.spoken ? await spoken(at) : null, wants.heard ? await heard(at) : null);
            }
            if (/\bResources\b/.test(test))
                await files(/\bgetResourceContent\b/.test(test));
        }
        // As the source of a function and not through `eval`, which the page's own rules may forbid.
        const functionDeclaration = `function(there) { "use strict"; const WebInspectorAudit = there ? this.audit : undefined; return (${test}\n)(WebInspectorAudit); }`;
        const on = handed || (await send("Runtime.evaluate", {expression: "globalThis", objectGroup: GROUP})).result.objectId;
        return Mako.answer(await send("Runtime.callFunctionOn", {objectId: on, functionDeclaration, arguments: [{value: !!handed}], objectGroup: "audit", silent: true, userGesture: /\bsimulateUserInteraction\b/.test(test)}));
    });
    add("Audit.teardown", async () => {
        if (!handed)
            throw new Error("Must call setup before calling teardown");
        await call("end").catch(() => {});
        handed = undefined;
        send("Runtime.releaseObjectGroup", {objectGroup: GROUP}).catch(() => {});
    });
})();
