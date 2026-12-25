// Sonari's translation of a page: finds what is written in it, hands it over a little at a time (what
// is on the screen first), and puts the translation in its place, with the page's own elements
// around the same words. It runs in a world of its own: the page's scripts do not reach it. What it
// hands over goes to the translator on this computer (see `translate_ui.rs`), and nowhere else.
(() => {
    if (globalThis.sonariTranslate) return;

    const names = words => new Set(words.split(' '));
    /// What runs in a line of words; everything else is a block of its own.
    const INLINE = names('a abbr acronym b bdi bdo big cite data del dfn em font i ins label mark nobr q rb rp rt ruby s small span strike strong sub sup time tt u var wbr br img');
    /// Never translated, nor anything in it.
    const LEFT = names('script style noscript template code pre kbd samp textarea select svg math canvas object embed iframe audio video link meta base');
    /// Kept in its place among the words, whatever it has.
    const WHOLE = names('img br wbr');
    const WRITTEN = ['title', 'placeholder', 'alt', 'aria-label'];
    /// How much is handed over at a time, in characters and in pieces.
    const MOST_TEXT = 1400;
    const MOST_PIECES = 24;
    /// The first time less, for the first words to come sooner.
    const FIRST_TEXT = 500;
    /// So many pieces are gone through for those that left the page.
    const MANY = 4000;
    /// The pieces ahead of the screen are translated as well, this far from it.
    const AHEAD = '60% 0px 100% 0px';
    const LETTERS = /\p{L}/u;

    let on = false;
    /// Counts the translations: what comes for one that ended is left alone.
    let run = 0;
    let next = 1;
    /// The pieces, by number and by the element whose place on the screen tells when they come; and
    /// the nodes that are of one already.
    let pieces = new Map();
    let owned = new WeakMap();
    let taken = new WeakSet();
    /// Those to hand over: seen first, then the rest as they come near.
    let near = [];
    let waiting = null;
    let watcher = null;
    let changes = null;
    /// What was translated already, for what a page writes again.
    let known = new Map();
    let kept = 0;
    /// The languages it went through: what is known is of no use to others.
    let way = '';
    let first = true;
    /// All that was wanted at first was known, and the window was not told that it is there.
    let placed = false;
    let many = MANY;

    const tag = node => node.localName || '';
    const escaped = text => text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
    const plain = text => text.replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"').replace(/&#39;|&apos;/g, "'").replace(/&nbsp;/g, '\u00a0').replace(/&amp;/g, '&');

    function left(element) {
        return LEFT.has(tag(element)) || element.isContentEditable || element.getAttribute('translate') === 'no'
            || element.classList.contains('notranslate');
    }

    /// Whether nothing under `element` is a block: its words are translated together.
    function runs(element) {
        for (const child of element.children) {
            if (left(child)) continue;
            if (!INLINE.has(tag(child)) || child.shadowRoot || !runs(child)) return false;
        }
        return true;
    }

    const says = node => LETTERS.test(node.data);

    // ----- Finding what is written -----

    /// The element whose place on the screen is that of `element`, which may have none of its own.
    function boxed(element) {
        let at = element;
        while (at.parentElement && !at.getClientRects().length && getComputedStyle(at).display === 'contents') at = at.parentElement;
        return at;
    }

    function add(piece) {
        piece.id = next++;
        pieces.set(piece.id, piece);
        for (const node of piece.nodes || []) taken.add(node);
        piece.at = boxed(piece.element || (piece.parent.nodeType === 1 ? piece.parent : piece.parent.host));
        const own = owned.get(piece.at) || [];
        own.push(piece);
        owned.set(piece.at, own);
        watcher.unobserve(piece.at);
        watcher.observe(piece.at);
    }

    /// Takes the words that stand by themselves between the blocks of `parent`.
    function line(parent, nodes) {
        while (nodes.length && !LETTERS.test(nodes[0].textContent) && nodes[0].nodeType === 3) nodes.shift();
        const written = nodes.some(node => node.nodeType === 3 ? says(node) : !left(node) && LETTERS.test(node.textContent));
        if (written) add({ parent, nodes });
    }

    function gather(root) {
        if (root.nodeType === 1) {
            attributes(root);
            if (left(root)) return;
            if (root.shadowRoot) enter(root.shadowRoot);
        }
        let words = [];
        const flush = () => { if (words.length) line(root, words); words = []; };
        for (const child of [...root.childNodes]) {
            if (taken.has(child)) { flush(); continue; }
            if (child.nodeType === 3) { words.push(child); continue; }
            if (child.nodeType !== 1) continue;
            if (INLINE.has(tag(child)) && !left(child) && !child.shadowRoot && runs(child)) {
                words.push(child);
                attributes(child);
                for (const inner of child.querySelectorAll('*')) attributes(inner);
                continue;
            }
            // What is never translated stays among the words around it, as a code in a sentence does.
            if (left(child) && words.length && getComputedStyle(child).display.startsWith('inline')) { words.push(child); continue; }
            flush();
            gather(child);
        }
        flush();
    }

    function attributes(element) {
        if (left(element) && tag(element) !== 'textarea') return;
        for (const name of WRITTEN) attribute(element, name, element.getAttribute(name));
        // What a button says is sent with the form when it has a name: that stays as the site knows it.
        if (tag(element) === 'input' && /^(submit|button|reset)$/.test(element.type) && !element.name) attribute(element, 'value', element.value);
    }

    function attribute(element, name, text) {
        if (!text || !LETTERS.test(text)) return;
        const own = owned.get(boxed(element)) || [];
        if (!own.some(piece => piece.element === element && piece.name === name && (piece.text === text || piece.after === text))) add({ element, name, text });
    }

    function enter(root) {
        changes.observe(root, { childList: true, subtree: true, characterData: true });
        gather(root);
    }

    // ----- Words as the translator takes them -----

    /// The piece as text, its elements told by number.
    function written(piece) {
        if (piece.name) return { text: piece.text, marked: false };
        piece.elements = [];
        piece.whole = [];
        piece.roomBefore = [];
        piece.roomAfter = [];
        const beside = (node, back) => {
            const other = back ? node.previousSibling : node.nextSibling;
            return other?.nodeType === 3 && (back ? /\s$/ : /^\s/).test(other.data);
        };
        const say = node => {
            if (node.nodeType === 3) return escaped(node.data);
            if (node.nodeType !== 1) return '';
            const n = piece.elements.push(node) - 1;
            piece.roomBefore[n] = beside(node, true);
            piece.roomAfter[n] = beside(node, false);
            piece.whole[n] = WHOLE.has(tag(node)) || left(node);
            if (piece.whole[n]) return `<img id="${n}">`;
            return `<b id="${n}">${[...node.childNodes].map(say).join('')}</b>`;
        };
        const text = piece.nodes.map(say).join('');
        return piece.elements.length ? { text, marked: true } : { text: plain(text), marked: false };
    }

    /// Reads back what [`written`] marked: a tree of words and numbers.
    function read(text) {
        const top = { n: -1, inside: [] };
        const open = [top];
        const part = /<(\/?)(b|img)(?:\s+id="?(\d+)"?)?\s*\/?>|([^<]+|<)/g;
        for (let m; (m = part.exec(text));) {
            const here = open[open.length - 1];
            if (m[4] !== undefined) here.inside.push(plain(m[4]));
            else if (m[1]) { if (open.length > 1) open.pop(); }
            else {
                const node = { n: Number(m[3] ?? -1), inside: [] };
                here.inside.push(node);
                if (m[2] === 'b') open.push(node);
            }
        }
        return top;
    }

    /// The translator loses spaces beside elements, or leaves one empty with its word beside it: each
    /// has room again on the side where it had some, unless a mark that takes none stands there.
    function space(piece, inside) {
        // What an element says; one kept whole (a code, a picture) counts as a word.
        const edge = part => typeof part === 'string' ? part : piece.whole[part.n] ? 'x' : part.inside.map(edge).join('');
        const out = [];
        for (let n = 0; n < inside.length; n++) {
            const part = inside[n];
            const before = out.at(-1);
            if (before !== undefined && typeof before !== typeof part) {
                const element = typeof part === 'string' ? before : part;
                const roomy = typeof part === 'string' ? piece.roomAfter[element.n] : piece.roomBefore[element.n];
                const one = edge(before), two = edge(part);
                const apart = /\s$/.test(one) || /^\s/.test(two) || !two || !one;
                if (roomy && !apart && /[\p{L}\p{N}"'”’)\]!?.,;:%]$/u.test(one) && /^[\p{L}\p{N}"'“‘(\[]/u.test(two)) {
                    if (typeof part === 'string') { out.push(` ${part}`); continue; }
                    out[out.length - 1] = `${before} `;
                }
            }
            if (typeof part !== 'string') part.inside = space(piece, part.inside);
            out.push(typeof part === 'string' ? part.replace(/ {2,}/g, ' ') : part);
        }
        // An element left with nothing between two words that touch.
        for (let n = 1; n + 1 < out.length; n++) {
            const [a, b, c] = [out[n - 1], out[n], out[n + 1]];
            if (typeof b !== 'string' && typeof a === 'string' && typeof c === 'string' && !edge(b) && / $/.test(a) && /^ /.test(c)) out[n + 1] = c.slice(1);
        }
        return out;
    }

    /// The spaces a text began and ended with, which the translator does not keep.
    const edges = text => [text.match(/^\s*/)[0], text.match(/\s*$/)[0]];

    /// Has `parent` hold `wanted` where `had` was, moving as little as it can: a page's own scripts
    /// go on finding their nodes under the same parent. The nodes it had to make go to `made`.
    function fill(parent, had, wanted, elements, used, made) {
        const texts = had.filter(node => node.nodeType === 3);
        const end = had.length ? had[had.length - 1].nextSibling : null;
        let at = had[0] || null;
        const put = node => {
            if (node === at) at = at.nextSibling;
            else parent.insertBefore(node, at && at.parentNode === parent ? at : end);
        };
        for (const part of wanted) {
            if (typeof part === 'string') {
                let node = texts.shift();
                if (!node) made.push(node = document.createTextNode(''));
                if (node.data !== part) node.data = part;
                put(node);
                continue;
            }
            const element = elements[part.n];
            if (!element || used.has(part.n) || element.contains(parent)) continue;
            used.add(part.n);
            put(element);
            if (!WHOLE.has(tag(element)) && !left(element)) fill(element, [...element.childNodes], part.inside, elements, used, made);
        }
        for (const node of texts) if (node.data) node.data = '';
    }

    /// Where every node of the piece was, to put it back.
    function remember(nodes) {
        return nodes.map(node => node.nodeType === 3 ? { node, data: node.data }
            : { node, inside: node.nodeType === 1 && !left(node) && !WHOLE.has(tag(node)) ? remember([...node.childNodes]) : null });
    }

    /// Puts back all of the piece that is still as this left it: what the page wrote since is its own.
    function undo(piece) {
        if (piece.name && piece.after !== undefined && value(piece) === piece.after) setValue(piece, piece.text);
        if (!piece.before) return;
        for (const node of piece.made) if (node.data === piece.put.get(node)) node.remove();
        if (piece.parent.isConnected || piece.nodes.some(node => node.parentNode === piece.parent)) putBack(piece.parent, piece.before, piece.put);
        piece.before = null;
    }

    function putBack(parent, was, put) {
        const own = new Set(was.map(entry => entry.node));
        const there = [...parent.childNodes].filter(node => own.has(node));
        const moved = there.length !== was.length || there.some((node, n) => node !== was[n].node);
        const end = there.length ? there[there.length - 1].nextSibling : null;
        for (const { node, data, inside } of was) {
            if (data !== undefined && node.data !== data && node.data === put.get(node)) node.data = data;
            if (moved && node.parentNode) parent.insertBefore(node, end);
            if (inside) putBack(node, inside, put);
        }
    }

    // ----- Putting the translation in -----

    const value = piece => piece.name === 'value' ? piece.element.value : piece.element.getAttribute(piece.name);
    function setValue(piece, text) {
        if (piece.name === 'value') piece.element.value = text;
        else piece.element.setAttribute(piece.name, text);
    }

    const now = piece => piece.nodes.map(node => node.textContent).join('');

    function show(piece, text) {
        if (piece.name) {
            if (value(piece) !== piece.text) return drop(piece);
            piece.after = text;
            return setValue(piece, text);
        }
        // The page wrote something else there in the meantime: that is translated on its own.
        if (piece.nodes.some(node => node.parentNode !== piece.parent) || written(piece).text !== piece.sent) {
            drop(piece);
            return piece.parent.isConnected && later(piece.parent);
        }
        piece.before = remember(piece.nodes);
        const inside = piece.marked ? space(piece, read(text).inside) : [text];
        const [start, end] = edges(piece.marked ? now(piece) : piece.sent);
        if (start && !(typeof inside[0] === 'string' && /^\s/.test(inside[0]))) inside.unshift(start);
        if (end && !(typeof inside.at(-1) === 'string' && /\s$/.test(inside.at(-1)))) inside.push(end);
        const made = [];
        fill(piece.parent, piece.nodes, inside, piece.elements || [], new Set(), made);
        piece.made = made;
        for (const node of made) taken.add(node);
        piece.put = new Map(made.map(node => [node, node.data]));
        const note = nodes => { for (const { node, inside } of nodes) if (node.nodeType === 3) piece.put.set(node, node.data); else if (inside) note(inside); };
        note(piece.before);
        piece.now = now(piece);
    }

    /// `piece` is not one any more; what is in its place is looked at anew if asked to.
    function drop(piece) {
        pieces.delete(piece.id);
        for (const node of [...(piece.nodes || []), ...(piece.made || [])]) taken.delete(node);
        const rest = (owned.get(piece.at) || []).filter(other => other !== piece);
        if (rest.length) owned.set(piece.at, rest);
        else owned.delete(piece.at);
    }

    // ----- Pages that go on changing -----

    let fresh = new Set();
    let timer = 0;
    function later(element) {
        fresh.add(element);
        timer ||= setTimeout(() => {
            timer = 0;
            const all = [...fresh].filter(element => element.isConnected);
            fresh = new Set();
            quietly(() => { for (const element of all) if (!all.some(other => other !== element && other.contains(element))) again(element); });
            if (pieces.size > many) quietly(sweep);
        }, 180);
    }

    /// Lets go of what left the page, as it was: a page that never ends would keep all of it.
    function sweep() {
        for (const piece of [...pieces.values()]) {
            const at = piece.parent || piece.element;
            if (!at || at.isConnected) continue;
            undo(piece);
            drop(piece);
        }
        many = Math.max(MANY, pieces.size * 2);
    }

    /// Looks at `element` anew, leaving what is translated in it, and still so, as it is.
    function again(element) {
        // Words inside a piece are looked at with all of it.
        let at = element;
        for (let up = element; up; up = up.parentNode || up.host) {
            if (up.nodeType === 1 && left(up)) return;
            if (taken.has(up) && up.parentNode) at = up.parentNode;
        }
        for (const piece of [...pieces.values()]) {
            if (piece.parent !== at) continue;
            const there = piece.nodes.every(node => node.parentNode === at);
            if (!there || (piece.now !== undefined ? piece.now !== now(piece) : piece.sent !== undefined && written(piece).text !== piece.sent)) {
                undo(piece);
                drop(piece);
            }
        }
        gather(at);
    }

    /// What this does to the page is not a change of the page's.
    function quietly(act) {
        const page = changes ? changes.takeRecords() : [];
        try { act(); } finally { changes?.takeRecords(); }
        if (page.length) changed(page);
    }

    function changed(records) {
        for (const { type, target, addedNodes } of records) {
            if (type === 'characterData') { if (says(target) && target.parentElement) later(target.parentElement); continue; }
            for (const node of addedNodes) {
                if (node.nodeType === 1) later(node);
                else if (node.nodeType === 3 && says(node) && node.parentElement) later(node.parentElement);
            }
        }
        named();
    }

    // ----- The title -----

    let title = null;
    function named() {
        const now = document.title;
        if (on && now && LETTERS.test(now) && (!title || (now !== title.text && now !== title.after))) {
            title = { id: next++, title: true, text: now, after: null };
            pieces.set(title.id, title);
            near.unshift(title);
            offer();
        }
    }

    // ----- Handing over -----

    /// The next pieces to translate, or nothing when there are none for now.
    function batch() {
        const out = [];
        let size = 0;
        while (near.length && out.length < MOST_PIECES && size < (first ? FIRST_TEXT : MOST_TEXT)) {
            const piece = near.shift();
            if (!pieces.has(piece.id) || piece.sent !== undefined) continue;
            const { text, marked } = piece.title ? { text: piece.text, marked: false } : written(piece);
            piece.sent = text;
            piece.marked = marked;
            const had = known.get((marked ? '<' : ' ') + text);
            if (had !== undefined) { quietly(() => place(piece, had)); placed = first; continue; }
            if (!text.trim()) continue;
            out.push([piece.id, text, marked]);
            size += text.length;
        }
        if (out.length) first = false;
        return out;
    }

    function place(piece, text) {
        if (!piece.title) return show(piece, text);
        piece.after = text;
        if (document.title === piece.text) document.title = text;
    }

    function offer() {
        if (!waiting) return;
        const out = batch();
        if (out.length || placed) {
            const tell = waiting;
            waiting = null;
            tell(handed(out));
        }
    }

    /// `out` as the window takes it: with nothing in it, the first words are there already.
    function handed(out) {
        first = placed = false;
        return { run, batch: out };
    }

    /// The sheet of Sonari's Reader, while it is open over the page.
    const reading = () => globalThis.sonariReader?.sheet?.();

    function begin() {
        changes = new MutationObserver(changed);
        watcher = new IntersectionObserver(near_now, { rootMargin: AHEAD, scrollMargin: AHEAD });
        named();
        const sheet = reading();
        if (sheet) enter(sheet);
        if (document.body) enter(document.body);
    }

    /// Leaves the page as it was written.
    function clear() {
        clearTimeout(timer);
        timer = 0;
        fresh = new Set();
        changes.disconnect();
        watcher.disconnect();
        for (const piece of [...pieces.values()].reverse()) undo(piece);
        if (title && document.title === title.after) document.title = title.text;
        title = null;
        pieces = new Map();
        owned = new WeakMap();
        taken = new WeakSet();
        near = [];
        changes = watcher = null;
        many = MANY;
    }

    function near_now(entries) {
        const come = [];
        for (const entry of entries) {
            if (!entry.isIntersecting) continue;
            watcher.unobserve(entry.target);
            for (const piece of owned.get(entry.target) || []) if (piece.sent === undefined) come.push([entry.boundingClientRect.top, piece]);
        }
        const height = innerHeight, sheet = reading();
        // What is under the sheet of the Reader comes after what is on it.
        const rank = ([top, piece]) => (top < 0 ? height - top : top) + (sheet && !sheet.contains(piece.at) ? 1e6 : 0);
        come.sort((a, b) => rank(a) - rank(b));
        near.push(...come.map(entry => entry[1]));
        offer();
    }

    globalThis.sonariTranslate = {
        /// What the page says its language is, and enough of its words to tell.
        look(after) {
            return new Promise(tell => setTimeout(() => tell(sample()), after));
        },
        /// Translates the page from now on, through the languages of `by`; answers as [`next`] does.
        start(by) {
            if (!on) {
                on = true;
                run++;
                if (by !== way) known = new Map(), kept = 0, way = by;
                begin();
            }
            return this.next();
        },
        /// The next words to translate, once there are any; `run` is 0 when it was stopped.
        next() {
            if (!on) return Promise.resolve({ run: 0, batch: [] });
            const out = batch();
            if (out.length || placed) return Promise.resolve(handed(out));
            waiting?.({ run: 0, batch: [] });
            return new Promise(tell => { waiting = tell; });
        },
        /// Shows `done`, a list of numbers and their translation, of translation `of`.
        give(of, done) {
            if (!on || of !== run) return Promise.resolve({ run: 0, batch: [] });
            quietly(() => {
                for (const [id, text] of done) {
                    const piece = pieces.get(id);
                    if (!piece || !text) continue;
                    if (kept < 2_000_000) {
                        known.set((piece.marked ? '<' : ' ') + piece.sent, text);
                        kept += text.length + piece.sent.length;
                    }
                    place(piece, text);
                }
            });
            return this.next();
        },
        /// The page is as it was written until what this returns is called: the Reader takes the
        /// article in between.
        pause() {
            if (!on) return null;
            const at = run;
            clear();
            return () => { if (on && at === run) begin(); };
        },
        /// Goes back to the page as it was written.
        stop() {
            if (!on) return { on };
            on = false;
            first = true;
            placed = false;
            clear();
            waiting?.({ run: 0, batch: [] });
            waiting = null;
            return { on };
        },
    };

    function sample() {
        const says = document.documentElement?.lang || document.querySelector('meta[http-equiv="content-language" i]')?.content || '';
        let text = '';
        const walk = document.body && document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT, {
            acceptNode: node => node.nodeType === 1 ? (left(node) ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_SKIP) : says_much(node) ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_SKIP,
        });
        while (walk && text.length < 4000 && walk.nextNode()) text += walk.currentNode.data.trim() + ' ';
        const no = document.documentElement?.getAttribute('translate') === 'no' || !!document.querySelector('meta[name="google" i][content="notranslate" i]');
        return { says, text: text.slice(0, 4000), no };
    }
    const says_much = node => node.data.length > 12 && says(node);
})();
