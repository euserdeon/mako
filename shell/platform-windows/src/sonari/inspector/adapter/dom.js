// The tree of elements, and what is done to it.
"use strict";
(() => {
    const {send, on} = Mako.cdp, say = Mako.say, add = (name, run) => Mako.commands[name] = run;
    // What is never drawn. Of all others it is looked up once they are on the screen.
    const NEVER = new Set(["base", "head", "link", "meta", "noscript", "script", "style", "template", "title"]);

    const node = (n) => {
        const to = {
            nodeId: n.nodeId, nodeType: n.nodeType, nodeName: n.nodeName, localName: n.localName, nodeValue: n.nodeValue, frameId: n.frameId,
            childNodeCount: n.childNodeCount, attributes: n.attributes, documentURL: n.documentURL, baseURL: n.baseURL, publicId: n.publicId,
            systemId: n.systemId, xmlVersion: n.xmlVersion, name: n.name, value: n.value, shadowRootType: n.shadowRootType,
            pseudoType: n.pseudoType,
        };
        if (n.children)
            to.children = n.children.map(node);
        if (n.contentDocument) {
            to.contentDocument = node(n.contentDocument);
            Mako.layout.frame(n.contentDocument.nodeId, n.frameId);
        }
        if (n.shadowRoots)
            to.shadowRoots = n.shadowRoots.map(node);
        if (n.templateContent)
            to.templateContent = node(n.templateContent);
        const pseudo = n.pseudoElements?.filter((p) => p.pseudoType === "before" || p.pseudoType === "after");
        if (pseudo?.length)
            to.pseudoElements = pseudo.map(node);
        if (n.nodeType === 1) {
            to.layoutFlags = NEVER.has(n.localName) ? [] : ["rendered"];
            if (n.localName.includes("-"))
                to.customElementState = "custom";
        }
        return to;
    };

    // What is in `<head>` comes when it is opened: the scripts written there may be long.
    add("DOM.getDocument", async () => {
        await send("DOM.enable");
        const root = node((await send("DOM.getDocument", {depth: 2})).root);
        Mako.layout.begin(root.nodeId);
        return {root};
    });
    // What the engine tells of the tree is passed on as it comes, and nothing here waits for the page:
    // on one that never rests, what waits would be a line that only grows. An answer that needs its
    // nodes finds them there, as the engine told of them first.
    const pass = (event, make = (p) => p) => on(`DOM.${event}`, (p) => say(`DOM.${event}`, make(p)));
    add("DOM.requestChildNodes", ({nodeId, depth}) => send("DOM.requestChildNodes", {nodeId, depth}));
    pass("setChildNodes", ({parentId, nodes}) => { Mako.layout.came(); return {parentId, nodes: nodes.map(node)}; });
    for (const same of ["attributeModified", "attributeRemoved", "characterDataModified", "childNodeCountUpdated", "shadowRootPopped", "pseudoElementRemoved"])
        pass(same);
    // Safari's interface would ask for each of these one by one, at every frame of an animation.
    on("DOM.inlineStyleInvalidated", ({nodeIds}) => Mako.layout.touch(nodeIds));
    pass("documentUpdated", (p) => { Mako.layout.clear(); done.length = undone.length = 0; doing = null; return p; });
    const inside = (n, ids = []) => { if (n) { ids.push(n.id); for (const c of n.children || []) inside(c, ids); for (const c of n.shadowRoots?.() || []) inside(c, ids); } return ids; };
    pass("childNodeRemoved", (p) => { Mako.layout.gone(inside(WI.domManager.nodeForId(p.nodeId))); return p; });
    pass("childNodeInserted", (p) => ({...p, node: node(p.node)}));
    pass("shadowRootPushed", (p) => ({hostId: p.hostId, root: node(p.root)}));
    pass("pseudoElementAdded", (p) => ({parentId: p.parentId, pseudoElement: node(p.pseudoElement)}));

    /// Runs `code` as a method of node `nodeId` and gives what it returns: a value, or an object of `group`.
    const onNode = async (nodeId, code, args = [], group) => {
        const {object} = await send("DOM.resolveNode", {nodeId, objectGroup: group || "mako"});
        const said = await send("Runtime.callFunctionOn", {objectId: object.objectId, functionDeclaration: code, arguments: args, returnByValue: !group, objectGroup: group, silent: true});
        if (!group)
            send("Runtime.releaseObjectGroup", {objectGroup: "mako"}).catch(() => {});
        if (said.exceptionDetails)
            throw new Error(said.exceptionDetails.exception?.description || said.exceptionDetails.text);
        return group ? said.result : said.result.value;
    };
    Mako.onNode = onNode;

    // What was done, to be undone. The engine keeps its own steps; what it knows nothing of is here,
    // each with how it is taken back and done again. A mark ends a step, whoever keeps it.
    let doing = null;
    const done = [], undone = [];
    Mako.did = (own) => { doing ||= {own: [], engine: false}; own ? doing.own.push(own) : doing.engine = true; undone.length = 0; };
    const mark = async () => {
        if (!doing)
            return;
        const step = doing;
        doing = null;
        done.push(step);
        if (step.engine)
            await send("DOM.markUndoableState");
    };
    add("DOM.markUndoableState", mark);
    add("DOM.undo", async () => {
        await mark();
        const step = done.pop();
        for (const own of step?.own.toReversed() || [])
            await own.undo();
        if (step?.engine)
            await send("DOM.undo");
        if (step)
            undone.push(step);
    });
    add("DOM.redo", async () => {
        const step = undone.pop();
        if (step?.engine)
            await send("DOM.redo");
        for (const own of step?.own || [])
            await own.redo();
        if (step)
            done.push(step);
    });

    for (const same of ["getOuterHTML", "getAttributes", "discardSearchResults", "focus", "querySelector", "querySelectorAll", "requestNode", "getSearchResults", "pushNodeByPathToFrontend"])
        add(`DOM.${same}`, (p) => send(`DOM.${same}`, p));
    for (const same of ["setNodeName", "setNodeValue", "removeNode", "setAttributeValue", "setAttributesAsText", "removeAttribute", "setOuterHTML"])
        add(`DOM.${same}`, async (p) => { const said = await send(`DOM.${same}`, p); Mako.did(); return said; });
    add("DOM.moveTo", async ({nodeId, targetNodeId, insertBeforeNodeId}) => { const said = await send("DOM.moveTo", {nodeId, targetNodeId, insertBeforeNodeId}); Mako.did(); return said; });
    add("DOM.performSearch", ({query, nodeIds, caseSensitive}) => send("DOM.performSearch", {query}));
    add("DOM.resolveNode", async ({nodeId, objectGroup}) => ({object: Mako.value((await send("DOM.resolveNode", {nodeId, objectGroup})).object)}));
    add("DOM.setInspectedNode", ({nodeId}) => send("DOM.setInspectedNode", {nodeId}));
    add("DOM.insertAdjacentHTML", async ({nodeId, position, html}) => {
        const put = await onNode(nodeId, `function(at,html){
            const outside=/^(beforebegin|afterend)$/i.test(at),box=outside?this.parentNode:this,had=new Set(box.childNodes);
            this.insertAdjacentHTML(at,html);
            const nodes=[...box.childNodes].filter((n)=>!had.has(n));
            return {nodes,box,next:nodes.at(-1)?.nextSibling};
        }`, [{value: position}, {value: html}], "mako-undo");
        const run = (functionDeclaration) => send("Runtime.callFunctionOn", {objectId: put.objectId, functionDeclaration, silent: true});
        Mako.did({
            undo: () => run("function(){this.nodes.forEach((n)=>n.remove())}"),
            redo: () => run("function(){const next=this.next?.parentNode===this.box?this.next:null;this.nodes.forEach((n)=>this.box.insertBefore(n,next))}"),
        });
    });
    const other = async (nodeId, code) => {
        const {object} = await send("DOM.resolveNode", {nodeId, objectGroup: "mako"});
        const {result} = await send("Runtime.callFunctionOn", {objectId: object.objectId, functionDeclaration: code, objectGroup: "mako", silent: true});
        return result.objectId && result.subtype !== "null" ? (await send("DOM.requestNode", {objectId: result.objectId})).nodeId : 0;
    };
    add("DOM.requestAssignedSlot", async ({nodeId}) => ({slotElementId: await other(nodeId, "function(){return this.assignedSlot}")}));
    add("DOM.requestAssignedNodes", async ({slotElementId}) => {
        const many = await onNode(slotElementId, "function(){return this.assignedNodes().length}"), assignedNodeIds = [];
        for (let i = 0; i < many; ++i)
            assignedNodeIds.push(await other(slotElementId, `function(){return this.assignedNodes()[${i}]}`));
        return {assignedNodeIds};
    });

    /// The element that is `backendNodeId` in the engine, shown in the tree.
    Mako.inspect = async (backendNodeId) => {
        const {nodeIds} = await send("DOM.pushNodesByBackendIdsToFrontend", {backendNodeIds: [backendNodeId]});
        say("DOM.inspect", {nodeId: nodeIds[0]});
        Mako.layout.came();
    };
    /// The one at `x`, `y` of the page on the screen, in pixels from its corner.
    Mako.inspectAt = async (x, y) => {
        // A node told of before there is a tree to put it in would be lost, and all those beside it.
        await new Promise((done) => WI.domManager.requestDocument(done));
        // The engine counts from where the page begins, in the page's own pixels.
        const [{result}, {cssVisualViewport: seen}] = await Promise.all([send("Runtime.evaluate", {expression: "devicePixelRatio", returnByValue: true}), send("Page.getLayoutMetrics")]);
        const dots = result.value * seen.scale;
        const {backendNodeId} = await send("DOM.getNodeForLocation", {x: Math.round(x / dots + seen.pageX), y: Math.round(y / dots + seen.pageY), includeUserAgentShadowDOM: false, ignorePointerEventsNone: false});
        await Mako.inspect(backendNodeId);
    };

    // Who hears what. Turned off, one is taken off its element and stays here to be put back.
    const heard = new Map, off = new Map, stopping = new Map, numbers = new Map, GROUP = "mako-listeners";
    let last = 0;
    /// The same one has the same number each time they are asked for.
    const number = (l, id, onWindow) => {
        const key = [id, !!onWindow, l.type, l.useCapture, l.scriptId, l.lineNumber, l.columnNumber].join(" "), own = numbers.get(key) || [];
        numbers.set(key, own);
        return own.find((n) => !off.has(n) && !heard.has(n)) || own[own.push(++last) - 1];
    };
    add("DOM.getEventListenersForNode", async ({nodeId, includeAncestors = true}) => {
        await send("Runtime.releaseObjectGroup", {objectGroup: GROUP});
        heard.clear();
        const {object} = await send("DOM.resolveNode", {nodeId, objectGroup: GROUP}), said = [];
        const of = async (objectId, id, onWindow) => {
            const tell = (l, eventListenerId, disabled) => {
                heard.set(eventListenerId, {l, objectId, id, onWindow});
                said.push({eventListenerId, type: l.type, useCapture: l.useCapture, isAttribute: false, nodeId: onWindow ? undefined : id, onWindow, passive: l.passive, once: l.once, disabled, hasBreakpoint: stopping.has(eventListenerId) || undefined, breakpointOptions: stopping.get(eventListenerId)?.options, location: {scriptId: l.scriptId, lineNumber: l.lineNumber, columnNumber: l.columnNumber}, handlerName: /^(?:async )?function\*? ([\w$]+)/.exec(l.originalHandler?.description || "")?.[1]});
            };
            // What the inspector itself waits for there, to leave, is not the page's.
            for (const l of (await send("DOMDebugger.getEventListeners", {objectId})).listeners.filter((l) => !["mako-styles", "mako-easel"].includes(l.type)))
                tell(l, number(l, id, onWindow));
            for (const [own, was] of off)
                if (was.id === id && !!was.onWindow === !!onWindow)
                    tell(was.l, own, true);
        };
        await of(object.objectId, nodeId);
        if (includeAncestors) {
            const up = await send("Runtime.callFunctionOn", {objectId: object.objectId, functionDeclaration: "function(){const r=[];for(let n=this.parentNode||this.host;n;n=n.parentNode||n.host)r.push(n);return r}", objectGroup: GROUP});
            for (const p of (await send("Runtime.getProperties", {objectId: up.result.objectId, ownProperties: true})).result.filter((p) => /^\d+$/.test(p.name)))
                await of(p.value.objectId, (await send("DOM.requestNode", {objectId: p.value.objectId})).nodeId);
            const {result: view} = await send("Runtime.callFunctionOn", {objectId: object.objectId, functionDeclaration: "function(){return (this.ownerDocument||this).defaultView}", objectGroup: GROUP});
            if (view.objectId)
                await of(view.objectId, nodeId, true);
        }
        return {listeners: said};
    });
    add("DOM.removeBreakpointForEventListener", ({eventListenerId}) => {
        const breakpointId = stopping.get(eventListenerId)?.breakpointId;
        stopping.delete(eventListenerId);
        Mako.listens(breakpointId);
        return breakpointId && send("Debugger.removeBreakpoint", {breakpointId});
    });
    add("DOM.setBreakpointForEventListener", async ({eventListenerId, options}) => {
        const l = heard.get(eventListenerId)?.l, condition = options?.condition || "";
        if (!l)
            throw new Error("Missing event listener for given eventListenerId");
        await Mako.commands["DOM.removeBreakpointForEventListener"]({eventListenerId});
        const {breakpointId} = await (l.handler?.type === "function" ? send("Debugger.setBreakpointOnFunctionCall", {objectId: l.handler.objectId, condition})
            : send("Debugger.setBreakpoint", {location: {scriptId: l.scriptId, lineNumber: l.lineNumber, columnNumber: l.columnNumber}, condition}));
        stopping.set(eventListenerId, {breakpointId, options});
        Mako.listens(breakpointId, {eventName: l.type, eventListenerId}, options);
    });
    const keep = async (objectId) => (await send("Runtime.callFunctionOn", {objectId, functionDeclaration: "function(){return this}", objectGroup: "mako-off", silent: true})).result.objectId;
    add("DOM.setEventListenerDisabled", async ({eventListenerId, disabled}) => {
        const one = heard.get(eventListenerId);
        if (!one || disabled === off.has(eventListenerId))
            return;
        const {l} = one, handler = l.originalHandler?.objectId || l.handler?.objectId;
        if (!handler)
            throw new Error("Missing handler");
        await send("Runtime.callFunctionOn", {objectId: one.objectId, silent: true, arguments: [{value: disabled}, {value: l.type}, {objectId: handler}, {value: {capture: l.useCapture, passive: l.passive, once: l.once}}],
            functionDeclaration: "function(off,type,run,how){off?this.removeEventListener(type,run,how):this.addEventListener(type,run,how)}"});
        if (disabled)
            off.set(eventListenerId, {...one, objectId: await keep(one.objectId), l: {...l, originalHandler: {...l.originalHandler, objectId: await keep(handler)}}});
        else
            off.delete(eventListenerId);
    });
    add("DOM.getSupportedEventNames", () => {
        const names = new Set;
        for (const of of [HTMLElement, Element, Document, Window, HTMLMediaElement, HTMLBodyElement])
            for (const name of Object.getOwnPropertyNames(of.prototype))
                if (/^on[a-z]/.test(name)) names.add(name.slice(2));
        for (const name of Object.getOwnPropertyNames(window)) if (/^on[a-z]/.test(name)) names.add(name.slice(2));
        return {eventNames: [...names]};
    });

    // What a screen reader is told of an element.
    add("DOM.getAccessibilityPropertiesForNode", async ({nodeId}) => {
        const {nodes} = await send("Accessibility.getPartialAXTree", {nodeId, fetchRelatives: true});
        const {node: {nodeName, backendNodeId, attributes = []}} = await send("DOM.describeNode", {nodeId}), own = nodes.find((n) => n.backendDOMNodeId === backendNodeId);
        const said = {exists: !!own, label: "", role: "", nodeId};
        if (!own)
            return {properties: said};
        const byId = new Map(nodes.map((n) => [n.nodeId, n])), has = new Map((own.properties || []).map((p) => [p.name, p.value]));
        const ids = async (backendNodeIds) => backendNodeIds.length ? (await send("DOM.pushNodesByBackendIdsToFrontend", {backendNodeIds})).nodeIds : undefined;
        const related = (name) => ids((has.get(name)?.relatedNodes || []).map((n) => n.backendDOMNodeId).filter(Boolean));
        const flag = (name) => has.has(name) ? has.get(name).value === true || has.get(name).value === "true" : undefined;
        const inside = (n) => (n?.childIds || []).map((id) => byId.get(id)).filter(Boolean).flatMap((c) => c.ignored || !c.backendDOMNodeId ? inside(c) : [c.backendDOMNodeId]);
        let up = byId.get(own.parentId);
        while (up?.ignored)
            up = byId.get(up.parentId);
        Object.assign(said, {
            label: own.name?.value || "", role: Mako.role(own, nodeName, attributes[attributes.indexOf("role") + 1 || attributes.length]), ignored: own.ignored || undefined,
            ignoredByDefault: own.ignored && !own.ignoredReasons?.some((r) => /ariaHidden|presentational/.test(r.name)) || undefined,
            hidden: own.ignoredReasons?.some((r) => /ariaHidden/.test(r.name)) || flag("hidden"),
            checked: has.get("checked")?.value?.toString(), pressed: flag("pressed"), disabled: flag("disabled"), expanded: flag("expanded"), focused: flag("focusable") === undefined ? undefined : !!flag("focused"),
            invalid: has.get("invalid")?.value?.toString(), readonly: flag("readonly"), required: flag("required"), selected: flag("selected"), busy: flag("busy"),
            isPopUpButton: has.has("hasPopup") ? has.get("hasPopup").value !== "false" : undefined,
            [/^heading$/.test(own.role?.value) ? "headingLevel" : "hierarchyLevel"]: has.get("level")?.value,
            liveRegionStatus: has.get("live")?.value, liveRegionAtomic: flag("atomic"), liveRegionRelevant: has.get("relevant")?.value?.split?.(" "),
            activeDescendantNodeId: (await related("activedescendant"))?.[0], controlledNodeIds: await related("controls"), flowedNodeIds: await related("flowto"), ownedNodeIds: await related("owns"),
            childNodeIds: await ids(inside(own)), parentNodeId: up?.backendDOMNodeId ? (await ids([up.backendDOMNodeId]))[0] : undefined,
        });
        for (const key in said)
            if (said[key] === undefined) delete said[key];
        return {properties: said};
    });
})();
