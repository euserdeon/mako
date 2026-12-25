// The memory of a page's scripts: the engine's own picture of it, in the shape WebKit gives to one.
"use strict";
(() => {
    const {send, on} = Mako.cdp, add = (name, run) => Mako.commands[name] = run;
    let chunks, taking = Promise.resolve();
    on("HeapProfiler.addHeapSnapshotChunk", ({chunk}) => chunks?.push(chunk));

    const INTERNAL = 1, OBJECT = 2, ELEMENT = 4;
    const told = (text) => {
        const {snapshot: {meta}, nodes, edges, strings} = JSON.parse(text), wide = meta.node_fields.length, long = meta.edge_fields.length;
        const n = Object.fromEntries(meta.node_fields.map((f, i) => [f, i])), e = Object.fromEntries(meta.edge_fields.map((f, i) => [f, i]));
        const kinds = meta.node_types[n.type], ways = meta.edge_types[e.type], classes = new Map, names = new Map, out = {version: 3, type: "Inspector", nodes: [], nodeClassNames: [], edges: [], edgeTypes: ["Internal", "Property", "Index", "Variable"], edgeNames: [], roots: [], labels: []};
        const index = (map, list, name) => { if (!map.has(name)) map.set(name, list.push(name) - 1); return map.get(name); };
        const labels = new Map, id = (at) => at ? nodes[at + n.id] : 0, made = (at) => kinds[nodes[at + n.type]] === "synthetic";
        const TAKEN = {closure: "Function", regexp: "RegExp", number: "number", string: "string", "concatenated string": "string", "sliced string": "string", symbol: "Symbol", bigint: "BigInt", code: "FunctionExecutable", "object shape": "Structure", array: "Butterfly", hidden: "InternalNode"};
        const what = (at) => {
            const kind = kinds[nodes[at + n.type]], name = strings[nodes[at + n.name]];
            if (kind === "object" || kind === "native") {
                // The page's own object is told with where the page is.
                const own = name.replace(/ \/ .*$/, "").replace(/^Detached /, ""), tag = /^<([\w-]+)/.exec(own)?.[1];
                const said = tag ? (globalThis.document?.createElement(tag).constructor.name || "HTMLElement") : own || "Object";
                return [said, tag || /^(HTML|SVG|MathML)\w*Element$|^(Text|Comment|HTMLDocument|Document|Node)$/.test(said) ? OBJECT | ELEMENT : kind === "native" && !/^[A-Z]\w+$/.test(said) ? INTERNAL : OBJECT];
            }
            return [TAKEN[kind] || "InternalNode", /^(closure|regexp)$/.test(kind) ? OBJECT : /^(string|concatenated string|sliced string|symbol|bigint|number)$/.test(kind) ? 0 : INTERNAL];
        };
        out.nodes.push(0, 0, index(classes, out.nodeClassNames, "<root>"), INTERNAL);
        const rooted = [], inside = [], count = nodes.length / wide;
        let edge = 0;
        for (let i = 0; i < count; ++i) {
            const at = i * wide, from = id(at), synthetic = made(at);
            if (at && !synthetic) {
                const [name, flags] = what(at);
                out.nodes.push(from, nodes[at + n.self_size], index(classes, out.nodeClassNames, name), flags);
            }
            for (const last = edge + nodes[at + n.edge_count]; edge < last; ++edge) {
                const here = edge * long, way = ways[edges[here + e.type]], to = edges[here + e.to_node], data = edges[here + e.name_or_index];
                if (way === "weak" || made(to))
                    continue;
                if (synthetic) {
                    rooted.push(id(to), strings[nodes[at + n.name]].replace(/^\((.*)\)$/, "$1"));
                    continue;
                }
                if (way === "element") inside.push(from, id(to), 2, data);
                else if (way === "property" || way === "shortcut") inside.push(from, id(to), 1, index(names, out.edgeNames, strings[data]));
                else if (way === "context") inside.push(from, id(to), 3, index(names, out.edgeNames, strings[data]));
                else inside.push(from, id(to), 0, 0);
            }
        }
        const seen = new Set;
        for (let i = 0; i < rooted.length; i += 2) {
            if (seen.has(rooted[i])) continue;
            seen.add(rooted[i]);
            out.edges.push(0, rooted[i], 0, 0);
            const label = index(labels, out.labels, rooted[i + 1]);
            out.roots.push(rooted[i], label, label);
        }
        for (const v of inside) out.edges.push(v);
        return JSON.stringify(out);
    };

    /// One at a time: the engine sends it in pieces, not told of which picture.
    Mako.heap = () => taking = taking.catch(() => {}).then(async () => {
        chunks = [];
        await send("HeapProfiler.enable");
        const timestamp = await Mako.recorder.now();
        await send("HeapProfiler.takeHeapSnapshot", {reportProgress: false});
        const text = chunks.join("");
        chunks = undefined;
        return {timestamp, snapshotData: told(text)};
    });
    add("Heap.enable", () => {});
    add("Heap.disable", () => {});
    add("Heap.gc", () => send("HeapProfiler.collectGarbage"));
    add("Heap.snapshot", () => Mako.heap());
    const object = async (heapObjectId, objectGroup) => (await send("HeapProfiler.getObjectByHeapObjectId", {objectId: String(heapObjectId), objectGroup})).result;
    add("Heap.getRemoteObject", async ({heapObjectId, objectGroup}) => ({result: Mako.value(await object(heapObjectId, objectGroup))}));
    add("Heap.getPreview", async ({heapObjectId}) => {
        const group = "mako-heap", it = await object(heapObjectId, group);
        try {
            if (it.type === "string")
                return {string: it.value};
            if (it.type === "function")
                return {functionDetails: (await Mako.commands["Debugger.getFunctionDetails"]({functionId: it.objectId})).details};
            return it.objectId ? await Mako.commands["Runtime.getPreview"]({objectId: it.objectId}) : {string: String(it.value ?? it.description)};
        } finally {
            send("Runtime.releaseObjectGroup", {objectGroup: group}).catch(() => {});
        }
    });
})();
