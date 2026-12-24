// Hides what a site shows of ads. Rules go into a style sheet of ours; what a sheet cannot say is
// looked for in steps, and again when the page changes. The blocker calls `hide` after this.

const unquoted = text => /^(["']).*\1$/s.test(text) ? text.slice(1, -1) : text;

// Whether something has `text`, or fits it when it is a regular expression.
const fits = text => {
    const parts = /^\/(.+)\/([a-z]*)$/s.exec(text);
    if (parts !== null) {
        const expression = new RegExp(parts[1], parts[2].replace('g', ''));
        return value => expression.test(value);
    }
    const plain = unquoted(text);
    return value => value.includes(plain);
};

const styled = pseudo => (nodes, said) => {
    const at = said.indexOf(':');
    const name = said.slice(0, at).trim();
    const wanted = said.slice(at + 1).trim();
    const fit = /^\/.+\/[a-z]*$/.test(wanted) ? fits(wanted) : value => value === wanted;
    return nodes.filter(node => fit(getComputedStyle(node, pseudo).getPropertyValue(name)));
};

const STEPS = {
    'text': (nodes, said) => { const fit = fits(said); return nodes.filter(node => fit(node.textContent)); },
    'long': (nodes, said) => nodes.filter(node => node.textContent.length >= Number(said)),
    'has': (nodes, said) => nodes.filter(node => pick(said, node, false).length !== 0),
    'not': (nodes, said) => nodes.filter(node => pick(said, node, true).length === 0),
    'up': (nodes, said) => {
        const steps = Number(said);
        const above = node => {
            if (steps > 0 === false) { return node.parentElement?.closest(said); }
            for (let left = steps; left > 0 && node; left--) { node = node.parentElement; }
            return node;
        };
        return nodes.map(above).filter(node => node && node !== document.documentElement);
    },
    'css': styled(null),
    'css-before': styled('::before'),
    'css-after': styled('::after'),
    'attr': (nodes, said) => {
        const [, name, value] = /^("[^"]+"|'[^']+'|[^=]+)(?:=(.*))?$/s.exec(said);
        const fit = [name, value ?? '/^/'].map(part => fits(unquoted(part)));
        return nodes.filter(node => [...node.attributes].some(a => fit[0](a.name) && fit[1](a.value)));
    },
    'path': (nodes, said) => fits(said)(location.pathname + location.search) ? nodes : [],
    'media': (nodes, said) => matchMedia(said).matches ? nodes : [],
    'xpath': (nodes, said) => nodes.flatMap(node => {
        const all = document.evaluate(said, node, null, XPathResult.ORDERED_NODE_SNAPSHOT_TYPE);
        return Array.from({ length: all.snapshotLength }, (_, n) => all.snapshotItem(n));
    }).filter(node => node instanceof Element),
    // All but these, what is in them and what they are in.
    'others': nodes => {
        const kept = new Set(nodes);
        const out = new Set();
        for (const node of nodes) {
            for (let at = node; at.parentElement && at !== document.body; at = at.parentElement) { kept.add(at); }
        }
        for (const node of kept) {
            if (node === document.body) { continue; }
            for (const near of node.parentElement?.children ?? []) {
                if (kept.has(near) === false && near.localName !== 'head') { out.add(near); }
            }
        }
        return [...out];
    },
    'watch': nodes => nodes,
    // The rest of a selector, from where the steps have come to.
    'more': (nodes, said) => nodes.flatMap(node => {
        const beside = node.parentElement;
        if (beside === null) { return []; }
        const nth = Array.prototype.indexOf.call(beside.children, node) + 1;
        return [...beside.querySelectorAll(`:scope > :nth-child(${nth})${said}`)];
    }),
};

// What `steps` find under `root`, or, with `itself`, whether they find `root`.
const pick = ({ s, t = [] }, root, itself) => {
    let nodes;
    if (root !== document && (itself || s === '')) {
        nodes = s === '' || root.matches(s) ? [root] : [];
    } else if (s === '') {
        nodes = t[0]?.[0] === 'xpath' ? [root] : [...root.querySelectorAll('*')];
    } else {
        nodes = [...root.querySelectorAll(/^[>+~]/.test(s) ? `:scope ${s}` : s)];
    }
    for (const [name, said] of t) {
        if (nodes.length === 0) { break; }
        nodes = [...new Set(STEPS[name](nodes, said))];
    }
    return nodes;
};

const named = said => /^\/.+\/[a-z]*$/.test(said) ? fits(said) : value => said.split('|').includes(value);
const DOES = {
    'style': (node, said) => {
        if (node.style.cssText.includes(said) === false) { node.style.cssText += `;${said}`; }
    },
    'remove': node => node.remove(),
    'remove-attr': (node, said) => {
        node.getAttributeNames().filter(named(said)).forEach(name => node.removeAttribute(name));
    },
    'remove-class': (node, said) => node.classList.remove(...[...node.classList].filter(named(said))),
};

const search = all => {
    // What was hidden, and how it was shown before.
    const hidden = new Map();
    const look = () => {
        const found = new Set();
        for (const steps of all) {
            try {
                const nodes = pick(steps, document, false);
                if (steps.a === undefined) { nodes.forEach(node => found.add(node)); continue; }
                nodes.forEach(node => DOES[steps.a[0]](node, steps.a[1]));
            } catch { all.delete(steps); }
        }
        for (const [node, before] of hidden) {
            if (found.has(node)) { continue; }
            node.style.setProperty('display', ...before);
            hidden.delete(node);
        }
        for (const node of found) {
            if (hidden.has(node) || node.style === undefined) { continue; }
            hidden.set(node, [node.style.getPropertyValue('display'), node.style.getPropertyPriority('display')]);
            node.style.setProperty('display', 'none', 'important');
        }
    };
    // Never more than a twentieth of the time, however much the page changes.
    let due = false;
    let wait = 0;
    const again = () => {
        if (due) { return; }
        due = true;
        setTimeout(() => requestAnimationFrame(() => {
            due = false;
            const from = performance.now();
            look();
            wait = Math.max(50, 20 * (performance.now() - from));
        }), wait);
    };
    const watched = [...all].flatMap(({ t = [] }) => t).filter(([name]) => name === 'watch');
    const attributes = watched.length === 0 ? {} : { attributes: true };
    new MutationObserver(again).observe(document, { childList: true, subtree: true, ...attributes });
    again();
};

const hide = (rules, steps) => {
    if (rules !== '') {
        const sheet = new CSSStyleSheet();
        sheet.replaceSync(rules);
        // A page that sets sheets of its own may drop this one.
        const wear = () => {
            const worn = document.adoptedStyleSheets;
            if (worn.includes(sheet) === false) { document.adoptedStyleSheets = [...worn, sheet]; }
        };
        wear();
        document.addEventListener('DOMContentLoaded', wear);
        self.addEventListener('load', wear);
    }
    if (steps.length !== 0) { search(new Set(steps)); }
};
