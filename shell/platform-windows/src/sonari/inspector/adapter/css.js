// Rules and styles.
"use strict";
(() => {
    const {send, on} = Mako.cdp, say = Mako.say, add = (name, run) => Mako.commands[name] = run;
    const sheets = new Map, places = new Map;
    const ORIGINS = {regular: "author", injected: "user", "user-agent": "user-agent", inspector: "inspector"};
    const PSEUDO = new Set(["first-line", "first-letter", "marker", "before", "after", "selection", "backdrop", "highlight", "target-text", "grammar-error", "spelling-error", "view-transition", "view-transition-group", "view-transition-image-pair", "view-transition-old", "view-transition-new"]);
    const SCROLL = {"scrollbar": "-webkit-scrollbar", "resizer": "-webkit-resizer", "scrollbar-thumb": "-webkit-scrollbar-thumb", "scrollbar-button": "-webkit-scrollbar-button", "scrollbar-track": "-webkit-scrollbar-track", "scrollbar-track-piece": "-webkit-scrollbar-track-piece", "scrollbar-corner": "-webkit-scrollbar-corner"};

    /// WebKit names a style, a rule or a group by its number in its sheet; here each is where it is
    /// written, and the numbers follow it as the text before it grows or shrinks.
    const number = (sheet, range, what) => {
        const at = `${range.startLine}:${range.startColumn}`;
        let of = places.get(sheet);
        if (!of)
            places.set(sheet, of = {ids: new Map, all: []});
        if (!of.ids.has(at))
            of.ids.set(at, of.all.push({}) - 1);
        const one = of.all[of.ids.get(at)];
        one.range = range;
        Object.assign(one, what);
        return {styleSheetId: sheet, ordinal: of.ids.get(at)};
    };
    const place = ({styleSheetId, ordinal}) => places.get(styleSheetId)?.all[ordinal];
    /// `text` took the place of `range` in `sheet`: what is written after it moved.
    const moved = (sheet, range, text) => {
        const of = places.get(sheet);
        if (!of)
            return;
        const lines = text.split("\n"), down = lines.length - 1 - (range.endLine - range.startLine);
        const right = (lines.length > 1 ? 0 : range.startColumn) + lines.at(-1).length - range.endColumn;
        const after = (line, column) => line > range.endLine || line === range.endLine && column >= range.endColumn;
        const go = (r) => {
            if (!r) return r;
            const to = {...r};
            for (const end of ["start", "end"])
                if (after(r[`${end}Line`], r[`${end}Column`])) {
                    to[`${end}Line`] += down;
                    if (r[`${end}Line`] === range.endLine) to[`${end}Column`] += right;
                }
            return to;
        };
        of.ids.clear();
        of.all.forEach((one, i) => {
            const own = one.range.startLine === range.startLine && one.range.startColumn === range.startColumn;
            if (own) {
                const to = go({...one.range, startLine: range.endLine, startColumn: range.endColumn});
                one.range = {...one.range, endLine: to.endLine, endColumn: to.endColumn};
            } else
                one.range = go(one.range);
            one.selector = go(one.selector);
            of.ids.set(`${one.range.startLine}:${one.range.startColumn}`, i);
        });
    };

    const style = (s) => {
        if (!s)
            return undefined;
        const written = !!s.range;
        return {
            styleId: s.styleSheetId && written ? number(s.styleSheetId, s.range) : undefined,
            cssProperties: s.cssProperties.filter((p) => !written || p.range || p.implicit).map((p) => ({
                name: p.name, value: p.value.replace(/\s*!important\s*$/, ""), priority: p.important ? "important" : "", implicit: p.implicit || undefined,
                text: p.text, parsedOk: p.parsedOk ?? true, status: p.disabled ? "disabled" : p.range ? "active" : "style", range: p.range,
            })),
            shorthandEntries: s.shorthandEntries.map(({name, value}) => ({name, value})),
            cssText: s.cssText, range: s.range,
        };
    };
    const GROUPS = [["media", "media-rule", (m) => m.text, (m) => ({mediaRule: "media-rule", importRule: "media-import-rule", linkedSheet: "media-link-node", inlineSheet: "media-style-node"})[m.source]],
        ["containerQueries", "container-rule", (c) => `${c.name ? c.name + " " : ""}${c.text}`], ["supports", "supports-rule", (s) => s.text], ["layers", "layer-rule", (l) => l.text],
        ["scopes", "scope-rule", (s) => s.text], ["startingStyles", "starting-style-rule", () => ""]];
    const rule = (r) => {
        const sheet = r.styleSheetId && sheets.get(r.styleSheetId), range = r.selectorList.selectors[0]?.range;
        const groupings = GROUPS.flatMap(([list, type, text, kind]) => (r[list] || []).map((g) => ({type: kind?.(g) || type, text: text(g), sourceURL: g.sourceURL || sheet?.sourceURL, range: g.range, ruleId: g.styleSheetId && g.range ? number(g.styleSheetId, g.range, {group: list}) : undefined})));
        for (const text of r.nestingSelectors || [])
            groupings.push({type: "style-rule", text});
        const whole = range && {...range, endLine: r.selectorList.selectors.at(-1).range.endLine, endColumn: r.selectorList.selectors.at(-1).range.endColumn};
        const said = {
            ruleId: r.styleSheetId && r.style.range ? number(r.styleSheetId, r.style.range, {selector: whole}) : undefined,
            selectorList: {
                selectors: r.selectorList.selectors.map((s) => ({text: s.text, specificity: s.specificity ? [s.specificity.a, s.specificity.b, s.specificity.c] : undefined})),
                text: r.selectorList.text,
                range: whole,
            },
            sourceURL: sheet?.sourceURL || undefined, sourceLine: range?.startLine || 0, origin: ORIGINS[r.origin], style: style(r.style), groupings: groupings.length ? groupings : undefined,
        };
        if (said.ruleId)
            place(said.ruleId).rule = said;
        return said;
    };
    const match = (m) => ({rule: rule(m.rule), matchingSelectors: m.matchingSelectors});

    const header = (h) => ({styleSheetId: h.styleSheetId, frameId: h.frameId, sourceURL: h.sourceURL, origin: ORIGINS[h.origin], title: h.title, disabled: h.disabled, isInline: h.isInline, startLine: h.startLine, startColumn: h.startColumn});
    on("CSS.styleSheetAdded", ({header: h}) => { sheets.set(h.styleSheetId, h); say("CSS.styleSheetAdded", {header: header(h)}); });
    // At each of these all that is shown of the chosen element is asked for again. An animation says so
    // at every frame: it is told of at once, and from then on now and then.
    const REST = 500, news = new Set;
    let told = -REST, telling = 0;
    const tell = () => { clearTimeout(telling); telling = 0; told = performance.now(); for (const styleSheetId of news) say("CSS.styleSheetChanged", {styleSheetId}); news.clear(); };
    on("CSS.styleSheetRemoved", ({styleSheetId}) => { news.delete(styleSheetId); sheets.delete(styleSheetId); places.delete(styleSheetId); say("CSS.styleSheetRemoved", {styleSheetId}); });
    on("CSS.styleSheetChanged", ({styleSheetId}) => {
        news.add(styleSheetId);
        const rest = told + REST - performance.now();
        if (rest <= 0) tell();
        else telling ||= setTimeout(tell, rest);
    });
    on("CSS.mediaQueryResultChanged", () => say("CSS.mediaQueryResultChanged", {}));

    // Both at once: what is asked next finds it on.
    add("CSS.enable", () => Promise.all([send("DOM.enable"), send("CSS.enable")]).then(() => {}));
    add("CSS.disable", () => ({}));
    add("CSS.getAllStyleSheets", () => ({headers: [...sheets.values()].map(header)}));
    add("CSS.getStyleSheetText", ({styleSheetId}) => send("CSS.getStyleSheetText", {styleSheetId}));
    add("CSS.setStyleSheetText", async ({styleSheetId, text}) => { await send("CSS.setStyleSheetText", {styleSheetId, text}); });
    add("CSS.getMatchedStylesForNode", async ({nodeId, includePseudo = true, includeInherited = true}) => {
        const s = await send("CSS.getMatchedStylesForNode", {nodeId});
        const said = {matchedCSSRules: (s.matchedCSSRules || []).map(match)};
        if (includePseudo)
            said.pseudoElements = (s.pseudoElements || []).map((p) => ({pseudoId: PSEUDO.has(p.pseudoType) ? p.pseudoType : SCROLL[p.pseudoType], matches: p.matches.map(match)})).filter((p) => p.pseudoId);
        if (includeInherited)
            said.inherited = (s.inherited || []).map((i) => ({inlineStyle: style(i.inlineStyle), matchedCSSRules: i.matchedCSSRules.map(match)}));
        return said;
    });
    add("CSS.getInlineStylesForNode", async ({nodeId}) => {
        const s = await send("CSS.getInlineStylesForNode", {nodeId});
        return {inlineStyle: style(s.inlineStyle), attributesStyle: style(s.attributesStyle)};
    });
    add("CSS.getComputedStyleForNode", ({nodeId}) => send("CSS.getComputedStyleForNode", {nodeId}).then(({computedStyle}) => ({computedStyle})));
    add("CSS.getFontDataForNode", async ({nodeId}) => {
        const {fonts} = await send("CSS.getPlatformFontsForNode", {nodeId});
        return {primaryFont: {displayName: fonts.sort((a, b) => b.glyphCount - a.glyphCount)[0]?.familyName || "", variationAxes: []}};
    });
    add("CSS.setStyleText", async ({styleId, text}) => {
        const {styleSheetId} = styleId, {range} = place(styleId);
        const {styles} = await send("CSS.setStyleTexts", {edits: [{styleSheetId, range, text}]});
        Mako.did();
        moved(styleSheetId, range, text);
        const said = style(styles[0]);
        said.styleId = styleId;
        return {style: said};
    });
    add("CSS.setRuleSelector", async ({ruleId, selector}) => {
        const one = place(ruleId), {selector: range, rule: was} = one;
        const {selectorList: l} = await send("CSS.setRuleSelector", {styleSheetId: ruleId.styleSheetId, range, selector});
        Mako.did();
        moved(ruleId.styleSheetId, range, selector);
        const last = l.selectors.at(-1).range;
        one.selector = {...l.selectors[0].range, endLine: last.endLine, endColumn: last.endColumn};
        was.selectorList = {selectors: l.selectors.map((s) => ({text: s.text, specificity: s.specificity ? [s.specificity.a, s.specificity.b, s.specificity.c] : undefined})), text: l.text, range: one.selector};
        return {rule: was};
    });
    const SETS = {media: ["setMediaText", "media"], containerQueries: ["setContainerQueryText", "containerQuery"], supports: ["setSupportsText", "supports"], scopes: ["setScopeText", "scope"]};
    add("CSS.setGroupingHeaderText", async ({ruleId, headerText}) => {
        const {group, range} = place(ruleId), [method, answer] = SETS[group] || [];
        if (!method)
            throw new Error("Not supported");
        const said = (await send(`CSS.${method}`, {styleSheetId: ruleId.styleSheetId, range, text: headerText}))[answer];
        Mako.did();
        moved(ruleId.styleSheetId, range, headerText);
        const [, type, text, kind] = GROUPS.find(([list]) => list === group);
        return {grouping: {type: kind?.(said) || type, text: text(said), ruleId, range: said.range, sourceURL: said.sourceURL}};
    });
    add("CSS.createStyleSheet", ({frameId}) => send("CSS.createStyleSheet", {frameId}));
    add("CSS.addRule", async ({styleSheetId, selector}) => {
        // At the end, on a line of its own.
        const {text} = await send("CSS.getStyleSheetText", {styleSheetId}), lines = text.split("\n");
        const line = lines.length - 1, column = lines.at(-1).length, ruleText = `${text.trim() ? "\n" : ""}${selector} {}`;
        const said = await send("CSS.addRule", {styleSheetId, ruleText, location: {startLine: line, startColumn: column, endLine: line, endColumn: column}});
        Mako.did();
        return {rule: rule(said.rule)};
    });
    add("CSS.forcePseudoState", ({nodeId, forcedPseudoClasses}) => send("CSS.forcePseudoState", {nodeId, forcedPseudoClasses}));
    // The same engine shows this page and the inspected one, so what it knows is asked here.
    add("CSS.getSupportedCSSProperties", () => {
        const names = new Set, probe = document.createElement("i").style;
        for (const key in probe) {
            const name = key.replace(/[A-Z]/g, (c) => "-" + c.toLowerCase()).replace(/^webkit-/, "-webkit-");
            if (typeof probe[key] === "string" && CSS.supports(name, "inherit"))
                names.add(name);
        }
        return {cssProperties: [...names].map((name) => {
            probe.cssText = `${name}: inherit`;
            const longhands = [...probe].filter((l) => l !== name);
            return longhands.length ? {name, longhands} : {name};
        })};
    });
    add("CSS.getSupportedSystemFontFamilyNames", () => ({fontFamilyNames: []}));
})();
