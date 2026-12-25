// Sonari's Reader: finds the article of the page it runs in, and shows it by itself as Safari does.
// It runs in a world of its own: the page only sees an empty element, and neither its styles nor its
// scripts reach what is in it. Sizes and motion are Safari 26's, measured on its screen.
(() => {
    if (globalThis.sonariReader) return;

    const names = words => new Set(words.split(' '));

    // ----- Reading the page -----

    /// What runs in a line of words; everything else is a block.
    const INLINE = names('a abbr acronym b bdi bdo big cite code data del dfn em font i ins kbd label mark nobr q rb rp rt ruby s samp small span strike strong sub sup time tt u var wbr');
    /// Never part of an article.
    const LEFT_OUT = names('script style noscript template link meta head input button select textarea nav aside dialog canvas object embed map menu progress meter footer svg datalist');
    const ROLES = names('navigation complementary dialog alertdialog alert search menu menubar toolbar tablist banner contentinfo button tooltip status');
    /// What only holds other blocks: what is said in it counts for what it is in.
    const TRANSPARENT = names('ul ol dl li dd dt table tbody thead tfoot tr blockquote figure');
    const HEADINGS = names('h1 h2 h3 h4 h5 h6');
    /// Names of what stands beside an article, whatever it holds; and of what often does.
    const BESIDE = /(^|[\s_-])(comments?|commentlist|disqus|respond|reply|related|relacionad[ao]s?|share|sharing|sharedaddy|compartilh\w*|social|sidebar|newsletter|subscri\w+|signup|sign-up|sponsor\w*|advert\w*|ads?|adsense|publicidade|outbrain|taboola|cookies?|consent|gdpr|paywall|popup|modal|breadcrumbs?|pagination|pager|player|noprint|no-print|print-none|sr-only|screen-reader\w*|visually-hidden|visuallyhidden|skip-link|editsection|navbox|navbar|toc|table-of-contents|most-read|mais-lidas|read-more|leia-mais|veja-mais|leia-tambem|veja-tambem)([\s_-]|$)/;
    const OFTEN_BESIDE = /(^|[\s_-])(widget|banner|promo\w*|teaser|toolbar|tools?|tags?|meta|recommend\w*|recomendad\w*|trending|author-bio|bio|footer|rodape|menu|nav|masthead|hatnote|metadata|carousel|slider|callout|cta)([\s_-]|$)/;
    /// What people say, however long it gets.
    const SAID = /(^|[\s_-])(comments?|commentlist|disqus|respond)([\s_-]|$)/;
    /// What an article cites, at its foot: part of it, but never what it is about, however long.
    const NOTES = /(^|[\s_-])(references|reflist|refbegin|citations|bibliography|footnotes|endnotes|referencias|bibliografia|notas)([\s_-]|$)/;
    const CONTENT = /article|body|content|entry|story|post|text|prose|markdown|materia|noticia|conteudo|contenido|cuerpo|corpo|artikel|beitrag|contenu/;
    const FILMS = /^((www\.)?youtube(-nocookie)?\.com|player\.vimeo\.com|(www|geo)\.dailymotion\.com|player\.twitch\.tv)$/;
    /// A line that only sends the reader somewhere else.
    const ELSEWHERE = /^\W*(leia|veja|confira|assista|read|see|watch|lea|lee|vea|lire|voir|lesen|leggi)\b.{0,24}?(mais|tamb[eé]m|more|also|m[aá]s|tambi[eé]n|aussi|auch|anche)\b/i;

    const named = el => `${el.id || ''} ${typeof el.className === 'string' ? el.className : ''}`.replace(/([a-z0-9])([A-Z])/g, '$1-$2').toLowerCase();
    const parentOf = el => el.parentElement || (el.parentNode && el.parentNode.host) || null;
    /// What is in `el` as it is seen, its own shadow tree and what is slotted into it included.
    const kids = el => {
        if (el.localName === 'slot') {
            const given = el.assignedNodes({ flatten: true });
            return given.length ? given : el.childNodes;
        }
        return el.shadowRoot ? el.shadowRoot.childNodes : el.childNodes;
    };
    const shown = el => el.checkVisibility({ visibilityProperty: true }) || getComputedStyle(el).display === 'contents';
    const words = el => (el.textContent || '').replace(/\s+/g, ' ').trim();
    const meta = name => {
        const el = document.querySelector(`meta[property="${name}"],meta[name="${name}"],meta[itemprop="${name}"]`);
        return el ? (el.content || '').replace(/\s+/g, ' ').trim() : '';
    };

    /// What the page says of itself to search engines, when it says it is an article.
    const told = () => {
        const about = {};
        for (const script of [...document.querySelectorAll('script[type="application/ld+json"]')].slice(0, 6)) {
            let data;
            try { data = JSON.parse(script.textContent); } catch { continue; }
            const each = (thing, depth) => {
                if (!thing || typeof thing !== 'object' || depth > 4) return;
                if (Array.isArray(thing)) return thing.forEach(t => each(t, depth + 1));
                if (thing['@graph']) each(thing['@graph'], depth + 1);
                if (![].concat(thing['@type'] || []).some(t => /Article|BlogPosting|Report$/.test(t))) return;
                about.article = true;
                about.title = about.title || thing.headline;
                // An encyclopedia says who keeps it and when a page of it was first made: no use here.
                if (![].concat(thing['@type']).some(t => /News|Blog|Report/.test(t))) return;
                about.date = about.date || thing.datePublished;
                const by = [].concat(thing.author || []).map(a => (typeof a === 'string' ? a : a && a.name)).filter(n => typeof n === 'string');
                about.author = about.author || by.join(', ');
            };
            each(data, 0);
        }
        return about;
    };

    /// Whether `el` stands beside the article rather than in it. `page` is how much the page's
    /// paragraphs say together.
    const beside = (el, name, page) => {
        if (LEFT_OUT.has(name)) return true;
        if (INLINE.has(name)) {
            return el.getAttribute('aria-hidden') === 'true' || !!el.className && BESIDE.test(named(el));
        }
        if (name === 'body' || name === 'main' || name === 'html') return false;
        const role = el.getAttribute('role');
        if (role && ROLES.has(role) || el.getAttribute('aria-hidden') === 'true' || el.getAttribute('aria-modal') === 'true') return true;
        if (name === 'form' && words(el).length < 500) return true;
        const called = named(el);
        if (called.length < 3 || HEADINGS.has(name)) return false;
        const strong = BESIDE.test(called);
        if (!strong && !OFTEN_BESIDE.test(called)) return false;
        // "has-sidebar" is on what holds the article too: what has most of the page is not beside it.
        if (el.querySelector('h1') || name === 'article' && !SAID.test(called)) return false;
        let has = 0;
        for (const p of el.querySelectorAll('p')) has += p.textContent.length;
        if (!SAID.test(called) && page > 200 && has > page * 0.5) return false;
        return strong || has < 200;
    };

    /// Whether `el` holds what the article cites. A name that is on most of the page says nothing.
    const cites = (el, page) => {
        if (HEADINGS.has(el.localName)) return false;
        if (!/^doc-(endnotes|bibliography|footnote)$/.test(el.getAttribute('role') || '') && !NOTES.test(named(el))) return false;
        if (el.querySelector('h1')) return false;
        let has = 0;
        for (const p of el.querySelectorAll('p')) has += p.textContent.length;
        return has <= page * 0.5;
    };

    /// Reads the whole page: how much each block says, how much of it is links, and how good each
    /// container is as the article's, and as that with what it cites (`withNotes`).
    const survey = () => {
        const chars = new Map(), linked = new Map(), points = new Map(), withNotes = new Map(), runs = [];
        let page = 0;
        for (const p of document.querySelectorAll('p')) page += p.textContent.length;
        const gives = [1, 0.5, 0.33, 0.25, 0.2];
        const score = run => {
            const said = run.text.replace(/\s+/g, ' ').trim();
            run.chars = said.length;
            if (!run.chars) return;
            runs.push(run);
            if (run.chars < 25 || run.linked / run.chars > 0.5 || HEADINGS.has(run.name) || run.name === 'figcaption') return;
            const worth = 1 + (said.match(/[,،、，;]/g) || []).length + Math.min(run.chars / 100, 3);
            let at = run.name === 'p' || run.name === 'pre' ? parentOf(run.el) : run.el;
            for (let step = 0; at && step < gives.length; at = parentOf(at)) {
                if (TRANSPARENT.has(at.localName) || INLINE.has(at.localName)) continue;
                const more = worth * gives[step];
                if (!run.notes) points.set(at, (points.get(at) || 0) + more);
                withNotes.set(at, (withNotes.get(at) || 0) + more);
                step += 1;
            }
        };
        // Gives back how much `el` says and how much of that is in links.
        const visit = (el, run, link, depth) => {
            let all = 0, inLinks = 0;
            for (const kid of kids(el)) {
                if (kid.nodeType === 3) {
                    const said = kid.data.replace(/\s+/g, ' ');
                    const long = said === ' ' ? 0 : said.length;
                    run.text += said;
                    all += long;
                    if (link) {
                        run.linked += long;
                        inLinks += long;
                    }
                    continue;
                }
                if (kid.nodeType !== 1 || depth > 400) continue;
                const name = kid.localName;
                if (beside(kid, name, page)) continue;
                const inline = INLINE.has(name);
                if (!inline && name !== 'br' && name !== 'img' && !shown(kid)) continue;
                let mine = run;
                if (!inline && name !== 'br') mine = { el: kid, name, text: '', linked: 0, notes: run.notes || cites(kid, page) };
                else if (name === 'br') run.text += ' ';
                const [a, b] = visit(kid, mine, link || name === 'a' && kid.hasAttribute('href'), depth + 1);
                if (mine !== run) score(mine);
                all += a;
                inLinks += b;
            }
            chars.set(el, all);
            linked.set(el, inLinks);
            return [all, inLinks];
        };
        const root = { el: document.body, name: 'body', text: '', linked: 0 };
        visit(document.body, root, false, 0);
        score(root);
        return { chars, linked, points, withNotes, runs, page };
    };

    const plain = text => text.toLowerCase().normalize('NFKD').replace(/[^\p{L}\p{N}]+/gu, ' ').trim();
    const alike = (a, b) => {
        const [x, y] = [plain(a), plain(b)];
        if (!x || !y) return false;
        const [short, long] = x.length < y.length ? [x, y] : [y, x];
        return long.includes(short) && short.length > long.length * 0.6;
    };
    /// The title the page gives itself for others to show, without the site's name beside it.
    const called = about => {
        const text = meta('og:title') || meta('twitter:title') || about.title || '';
        const site = meta('og:site_name').toLowerCase(), all = text.toLowerCase();
        if (!site || text.length < site.length + 6) return text;
        const rest = all.startsWith(site) ? text.slice(site.length) : all.endsWith(site) ? text.slice(0, -site.length) : '';
        const cut = rest.replace(/^\s*[|\u2013\u2014\u00b7\u00bb:-]\s+|\s+[|\u2013\u2014\u00b7\u00bb:-]\s*$/, '');
        return cut && cut !== rest ? cut : text;
    };

    const within = (el, roots) => {
        for (let at = el; at; at = parentOf(at)) if (roots.includes(at)) return true;
        return false;
    };
    const elsewhere = a => /^https?:$/.test(a.protocol) && (a.origin + a.pathname + a.search) !== (location.origin + location.pathname + location.search);

    /// The article: the elements that hold it, or nothing.
    const find = () => {
        if (!document.body || /^(video|music|profile)/.test(meta('og:type'))) return null;
        const read = survey();
        const density = el => (read.linked.get(el) || 0) / Math.max(read.chars.get(el) || 0, 1);
        const worth = (el, points = read.points) => {
            const base = points.get(el);
            if (!base) return 0;
            const name = el.localName, called = named(el);
            let by = name === 'article' ? 1.25 : 1;
            if (el.getAttribute('itemprop') === 'articleBody') by *= 1.6;
            else if (called.length > 2 && CONTENT.test(called)) by *= 1.2;
            return base * by * (1 - density(el));
        };
        const about = told();
        const choose = home => {
            let best = null, most = 0;
            for (const el of read.points.keys()) {
                const w = !home || home.contains(el) ? worth(el) : 0;
                if (w > most) [best, most] = [el, w];
            }
            return [best, most];
        };
        // The next story, or one somebody paid for, may be longer than the page's own.
        const said = called(about);
        const title = said && [...document.querySelectorAll('h1,h2')].find(h => alike(words(h), said));
        const home = title && title.closest('article');
        let [best, most] = home ? choose(home) : [null, 0];
        if (most < 5) [best, most] = choose(null);
        if (!best) return null;
        // An article cut into sections is what holds them all.
        for (let up = parentOf(best); best !== home && up && up.localName !== 'html'; up = parentOf(up)) {
            if (worth(up) < most * 0.75) break;
            best = up;
            most = worth(up);
        }
        const roots = [];
        const up = best.localName === 'body' ? null : parentOf(best);
        for (const el of up ? kids(up) : [best]) {
            if (el.nodeType !== 1) continue;
            const long = read.chars.get(el) || 0;
            if (el === best || worth(el, read.withNotes) >= most * 0.2 || el.localName === 'p' && long >= 80 && density(el) < 0.25) roots.push(el);
        }

        let total = 0, blocks = 0, cards = 0;
        for (const run of read.runs) {
            if (HEADINGS.has(run.name) || !within(run.el, roots)) continue;
            if (run.linked / run.chars > 0.35) {
                if (run.linked / run.chars > 0.8 && run.chars >= 25 && run.name !== 'li' && run.name !== 'td') cards += 1;
                continue;
            }
            total += run.chars;
            if (run.chars >= 80) blocks += 1;
        }
        // A list of other pages is not an article: its headings are links away from here.
        let titles = 0, away = 0;
        for (const root of roots) {
            for (const h of root.querySelectorAll('h1,h2,h3,h4')) {
                const say = words(h).length;
                if (!say || !read.chars.has(h)) continue;
                titles += 1;
                const over = h.closest('a[href]');
                const links = over ? [over] : [...h.querySelectorAll('a[href]')].filter(a => words(a).length > say * 0.7);
                if (links.some(elsewhere)) away += 1;
            }
        }
        if (away >= 4 && away > titles * 0.6 || cards >= 8 && cards >= blocks) return null;
        const says = about.article || meta('og:type') === 'article' || !!document.querySelector('[itemprop="articleBody"]');
        const front = location.pathname.length < 2 && !location.search;
        const enough = front ? total >= 1500 && blocks >= 5 && total / blocks >= 150
            : says ? total >= 300 && blocks >= 1
                : total >= 500 && blocks >= 2 || total >= 900 && blocks >= 1;
        return enough ? { roots, read, about, density } : null;
    };

    // ----- What stands over the article: its title, who wrote it and when -----

    const follows = (a, b) => !!(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);

    const over = article => {
        const { read, about } = article;
        const first = read.runs.filter(r => r.chars >= 80 && !HEADINGS.has(r.name) && r.linked / r.chars < 0.35 && within(r.el, article.roots))
            .reduce((a, r) => (!a || follows(r.el, a) ? r.el : a), null);
        const used = new Set();
        const seen = el => el.checkVisibility({ visibilityProperty: true });
        const before = el => !first || follows(el, first) || el.contains(first);

        const said = called(about);
        const tab = plain(document.title);
        const out = h => { for (let at = h; at; at = parentOf(at)) if (beside(at, at.localName, read.page)) return true; return false; };
        const tops = [...document.querySelectorAll('h1,h2')].filter(h => seen(h) && words(h) && !out(h));
        const firsts = tops.filter(h => h.localName === 'h1' && before(h));
        // A page's title begins with the article's, and ends with the site's.
        let head = tops.find(h => said && alike(words(h), said))
            || tops.filter(h => words(h).length > 5 && tab.includes(plain(words(h)))).sort((a, b) => tab.indexOf(plain(words(a))) - tab.indexOf(plain(words(b))))[0]
            || (firsts.length === 1 ? firsts[0] : null);
        let title = head ? words(head) : said;
        if (!title) {
            // The page's own title, without the site's name after it.
            const parts = document.title.split(/\s+[|\u2013\u2014\u00b7\u00bb:-]\s+/).filter(p => p && p !== site);
            title = parts.length > 1 && parts[0].split(' ').length > 2 ? parts[0] : parts.join(' - ') || document.title;
        }
        if (head) used.add(head);
        const after = el => !head || follows(head, el);

        const who = [...document.querySelectorAll('.byline,.by-line,[class*="byline"],[class*="Byline"],[rel~="author"],[itemprop~="author"],[class*="author-name"],[class*="authorName"],.author,.autor')]
            .filter(el => seen(el) && after(el) && before(el) && !(first && el.contains(first)))
            .filter(el => { const n = words(el).length; return n > 1 && n <= 100; })[0];
        const when = [...document.querySelectorAll('time,[itemprop="datePublished"],[class*="publish"],[class*="pubdate"]')]
            .filter(el => seen(el) && after(el) && before(el) && /\d/.test(el.textContent))
            .filter(el => { const n = words(el).length; return n > 1 && n <= 60; })[0];
        const say = el => {
            let said = '';
            for (const kid of kids(el)) {
                if (kid.nodeType === 3) said += kid.data;
                else if (kid.nodeType === 1 && kid !== when && !LEFT_OUT.has(kid.localName) && kid.getAttribute('role') !== 'button' && seen(kid)) said += ` ${say(kid)} `;
            }
            return said.replace(/\s+/g, ' ').replace(/ ([,.;:)])/g, '$1').trim();
        };
        let date = when ? words(when) : '';
        let by = who ? say(who) : '';
        if (date && by.includes(date)) by = by.replace(date, '');
        by = by.replace(/^[\s\u00b7\u2022|,\u2013\u2014-]+|[\s\u00b7\u2022|,\u2013\u2014-]+$/g, '');
        if (!by) {
            const author = meta('author') || about.author || '';
            if (author && !/^https?:/.test(author) && author.length <= 100) by = author;
        }
        if (!date) {
            const stamp = new Date(meta('article:published_time') || about.date || meta('datePublished') || NaN);
            if (!Number.isNaN(stamp.getTime())) {
                try {
                    date = new Intl.DateTimeFormat(document.documentElement.lang || undefined, { dateStyle: 'long' }).format(stamp);
                } catch { /* A language the page made up: no date. */ }
            }
        }
        for (const el of [who, when]) if (el) used.add(el);

        const deck = [...document.querySelectorAll('[class*="subtitle"],[class*="sub-title"],[class*="standfirst"],[class*="deck"],[class*="subhead"],[class*="linha-fina"],[class*="linhafina"],[class*="excerpt"],[itemprop="alternativeHeadline"]')]
            .find(el => seen(el) && after(el) && before(el) && !el.contains(first) && el !== first && words(el).length > 20 && words(el).length <= 400 && !el.querySelector('p + p,ul,img'));
        if (deck) used.add(deck);

        // A large picture over the words, outside what holds them.
        const wide = (first || article.roots[0]).getBoundingClientRect().width;
        const lead = [...document.images].find(img => {
            if (!seen(img) || within(img, article.roots) || !after(img) || first && !follows(img, first)) return false;
            const box = img.getBoundingClientRect();
            if (box.width < Math.max(wide * 0.6, 320) || box.height < 150) return false;
            for (let at = img; at; at = parentOf(at)) if (beside(at, at.localName, read.page)) return false;
            return true;
        });
        return { title, by, date, deck: deck ? words(deck) : '', lead, used };
    };

    // ----- Making the article anew -----

    const make = name => document.createElement(name);
    const BLOCKS = 'p,div,ul,ol,dl,table,h1,h2,h3,h4,h5,h6,figure,blockquote,pre,section,article,iframe,video,picture';
    const KEPT = { em: 'em', i: 'em', strong: 'strong', b: 'strong', code: 'code', tt: 'code', samp: 'code', kbd: 'kbd', sub: 'sub', sup: 'sup', mark: 'mark', small: 'small', u: 'u', s: 's', strike: 's', del: 'del', ins: 'ins', q: 'q', cite: 'cite', abbr: 'abbr', var: 'var', dfn: 'dfn', ruby: 'ruby', rt: 'rt', rp: 'rp', bdi: 'bdi', bdo: 'bdo' };

    /// The article made of new elements that carry nothing of the page's but its words, links and
    /// pictures. `pairs` are the page's blocks and the ones that stand for them.
    const build = (article, top) => {
        const { read } = article;
        const pairs = [], ids = new Map();
        const pair = (from, to) => {
            pairs.push([from, to]);
            if (from.id && !ids.has(from.id)) ids.set(from.id, to);
            return to;
        };
        const stays = el => {
            const name = el.localName;
            if (top.used.has(el) || beside(el, name, read.page)) return false;
            if (name === 'img' || name === 'br' || INLINE.has(name)) return true;
            if (!shown(el)) return false;
            // A list of links to elsewhere, or a box of them.
            const all = read.chars.get(el) || 0;
            if (/^(div|section|ul|ol|table|article|p)$/.test(name) && all && all < 1200 && article.density(el) > 0.4) {
                if (ELSEWHERE.test(words(el))) return false;
                if (name !== 'p' && article.density(el) > 0.7) return el.querySelectorAll('a[href]').length < 3;
            }
            return true;
        };
        const picture = from => {
            const img = from.localName === 'img' ? from : from.querySelector('img');
            if (!img) return null;
            const later = ['data-src', 'data-original', 'data-lazy-src', 'data-lazy', 'data-full-src', 'data-url'].map(n => img.getAttribute(n)).find(v => v && !v.startsWith('data:'));
            const stub = !img.currentSrc || img.currentSrc.startsWith('data:') && img.currentSrc.length < 2000 || img.complete && img.naturalWidth < 3;
            let src = stub && later ? later : img.currentSrc || img.getAttribute('src') || later;
            if (!src || stub && !later && img.complete) return null;
            try { src = new URL(src, document.baseURI).href; } catch { return null; }
            if (!/^(https?|data|blob):/.test(src)) return null;
            const box = img.getBoundingClientRect();
            const w = stub ? 0 : img.naturalWidth || +img.getAttribute('width') || box.width;
            const h = stub ? 0 : img.naturalHeight || +img.getAttribute('height') || box.height;
            if (img.alt && alike(img.alt, top.title)) return null;
            const out = make('img');
            out.alt = img.alt;
            out.decoding = 'async';
            if (img.referrerPolicy) out.referrerPolicy = img.referrerPolicy;
            if (w && h) {
                // Drawn small in a line of words (a formula, a sign): as large as it was there.
                if (box.height && box.height <= 48 && box.width <= 400 || h <= 48 && w <= 48) {
                    out.className = 'small';
                    const size = parseFloat(getComputedStyle(img).fontSize) || 16;
                    out.style.width = `${(box.width || w) / size}em`;
                    out.style.height = `${(box.height || h) / size}em`;
                    out.style.verticalAlign = getComputedStyle(img).verticalAlign.replace(/^(-?[\d.]+)px$/, (_, v) => `${v / size}em`);
                } else {
                    if (w < 100 && h < 100) return null;
                    out.width = w;
                    out.height = h;
                }
            }
            out.src = src;
            return out;
        };
        /// A formula, wherever the page keeps the one meant for reading.
        const formula = from => {
            const math = from.localName === 'math' ? from : from.querySelector('math');
            if (!math) return null;
            const copy = el => {
                const out = document.createElementNS('http://www.w3.org/1998/Math/MathML', el.localName);
                for (const { name, value } of el.attributes) if (!/^on|href|^(id|class|style)$/i.test(name)) out.setAttribute(name, value);
                for (const kid of el.childNodes) {
                    if (kid.nodeType === 3) out.append(kid.data);
                    else if (kid.nodeType === 1 && !/^annotation/.test(kid.localName)) out.append(copy(kid));
                }
                return out;
            };
            return copy(math);
        };
        const isFormula = el => el.localName === 'math' || el.localName === 'mjx-container' || el.classList.contains('katex') || el.classList.contains('mwe-math-element');

        const span = (from, into) => {
            for (const kid of kids(from)) {
                if (kid.nodeType === 3) into.append(kid.data);
                else if (kid.nodeType === 1) one(kid, into);
            }
        };
        const one = (from, into) => {
            const name = from.localName;
            if (isFormula(from)) {
                const math = formula(from);
                if (math) into.append(math);
                return;
            }
            if (!stays(from)) return;
            if (name === 'br') return void into.append(make('br'));
            if (name === 'img' || name === 'picture') {
                const pic = picture(from);
                if (pic) into.append(pic);
                return;
            }
            let kept = KEPT[name];
            if (name === 'a') {
                const to = from.href;
                if (from.hasAttribute('href') && typeof to === 'string' && /^(https?|mailto|tel|ftp|file):/i.test(to)) kept = 'a';
            } else if (!kept && (name === 'span' || name === 'font') && from.parentElement) {
                // Bold and slanted by its style alone.
                const [mine, its] = [getComputedStyle(from), getComputedStyle(from.parentElement)];
                if (+mine.fontWeight >= 600 && +its.fontWeight < 600) kept = 'strong';
                else if (mine.fontStyle === 'italic' && its.fontStyle !== 'italic') kept = 'em';
            }
            if (!kept) {
                if (from.id && !ids.has(from.id)) ids.set(from.id, into);
                return span(from, into);
            }
            const out = make(kept);
            if (kept === 'a') {
                out.href = from.href;
                if (from.target) out.target = from.target;
                if (from.rel) out.rel = from.rel;
            }
            if (from.title && name === 'abbr') out.title = from.title;
            if (from.dir) out.dir = from.dir;
            if (from.id && !ids.has(from.id)) ids.set(from.id, out);
            span(from, out);
            if (out.textContent || out.querySelector('img,math')) into.append(out);
        };

        const empty = el => !el.textContent.replace(/[\s\u00a0\u200b]+/g, '') && !el.querySelector('img:not(.small),img[alt]:not([alt=""]),math,video,audio,iframe');
        /// A block with one paragraph and nothing else holds its words itself.
        const loosen = el => {
            const only = el.firstElementChild;
            if (only && only.localName === 'p' && (el.children.length === 1 || /^(ul|ol)$/.test(only.nextElementSibling.localName) && el.children.length === 2)) {
                for (const p of pairs) if (p[1] === only) p[1] = el;
                only.replaceWith(...only.childNodes);
            }
            return el;
        };
        /// Puts what is in `from` into `into` as blocks: words loose in it become paragraphs.
        const flow = (from, into) => {
            let line = null;
            const close = () => {
                if (line) {
                    while (line.lastChild && (line.lastChild.nodeName === 'BR' || line.lastChild.nodeType === 3 && !line.lastChild.data.trim())) line.lastChild.remove();
                    if (!empty(line)) into.append(pair(from, line));
                }
                line = null;
            };
            const open = () => (line = line || make('p'));
            for (const kid of kids(from)) {
                if (kid.nodeType === 3) {
                    if (line || kid.data.trim()) open().append(kid.data);
                    continue;
                }
                if (kid.nodeType !== 1) continue;
                const name = kid.localName;
                if (name === 'br') {
                    if (!line) continue;
                    // Two of them part paragraphs.
                    let last = line.lastChild;
                    while (last && last.nodeType === 3 && !last.data.trim()) last = last.previousSibling;
                    if (last && last.nodeName === 'BR') close();
                    else line.append(make('br'));
                    continue;
                }
                if (isFormula(kid)) {
                    one(kid, open());
                    continue;
                }
                if (name === 'img' || name === 'picture') {
                    const pic = stays(kid) ? picture(kid) : null;
                    if (!pic) continue;
                    if (pic.className === 'small') {
                        open().append(pic);
                    } else {
                        close();
                        into.append(pair(kid, pic));
                    }
                    continue;
                }
                if (INLINE.has(name)) {
                    const block = kid.querySelector(BLOCKS) || !words(kid) && kid.querySelector('img');
                    if (!block) {
                        one(kid, open());
                    } else if (stays(kid)) {
                        close();
                        flow(kid, into);
                    }
                    continue;
                }
                if (!stays(kid)) continue;
                close();
                blockOf(kid, name, into);
            }
            close();
        };
        const blockOf = (from, name, into) => {
            if (HEADINGS.has(name)) {
                const out = make(name === 'h1' ? 'h2' : name);
                span(from, out);
                if (!empty(out) && !(alike(words(from), top.title) && !into.querySelector('p'))) into.append(pair(from, out));
                return;
            }
            if (name === 'ul' || name === 'ol') {
                const out = make(name);
                if (name === 'ol') {
                    if (from.start !== 1) out.start = from.start;
                    if (from.reversed) out.reversed = true;
                    if (from.type) out.type = from.type;
                }
                for (const kid of kids(from)) {
                    if (kid.nodeType !== 1 || !stays(kid)) continue;
                    if (kid.localName === 'ul' || kid.localName === 'ol') {
                        blockOf(kid, kid.localName, out.lastElementChild || out);
                        continue;
                    }
                    const item = make('li');
                    flow(kid, item);
                    if (!empty(item)) out.append(pair(kid, loosen(item)));
                }
                if (out.firstElementChild) into.append(out);
                return;
            }
            if (name === 'dl') {
                const out = make('dl');
                for (const kid of from.querySelectorAll('dt,dd')) {
                    if (!stays(kid)) continue;
                    const item = make(kid.localName);
                    flow(kid, item);
                    if (!empty(item)) out.append(pair(kid, loosen(item)));
                }
                if (out.firstElementChild) into.append(out);
                return;
            }
            if (name === 'blockquote') {
                const out = make('blockquote');
                flow(from, out);
                if (!empty(out)) into.append(out);
                return;
            }
            if (name === 'pre') {
                const said = (from.innerText || from.textContent).replace(/^\n+|\s+$/g, '');
                if (!said) return;
                const out = make('pre'), box = make('div');
                out.append(said);
                box.className = 'wide';
                box.append(out);
                into.append(pair(from, box));
                return;
            }
            if (name === 'table') return tableOf(from, into);
            if (name === 'figure') {
                const out = make('figure');
                flow(from, out);
                if (out.querySelector('img:not(.small),video,audio,iframe')) into.append(pair(from, out));
                else into.append(...[...out.childNodes].filter(n => n.localName !== 'figcaption'));
                return;
            }
            if (name === 'figcaption') {
                const out = make('figcaption');
                flow(from, out);
                if (!empty(out)) into.append(loosen(out));
                return;
            }
            if (name === 'hr') return void into.append(make('hr'));
            if (name === 'video' || name === 'audio') {
                const src = [from.currentSrc, from.src, ...[...from.querySelectorAll('source')].map(s => s.src)].find(s => /^https?:/.test(s || ''));
                if (src) {
                    const out = make(name);
                    out.controls = true;
                    out.preload = 'none';
                    if (from.poster) out.poster = from.poster;
                    out.src = src;
                    into.append(pair(from, out));
                } else if (from.poster) {
                    const out = make('img');
                    out.src = from.poster;
                    into.append(pair(from, out));
                }
                return;
            }
            if (name === 'iframe') {
                let to;
                try { to = new URL(from.src || from.getAttribute('data-src') || '', document.baseURI); } catch { return; }
                if (to.protocol !== 'https:' || !FILMS.test(to.hostname)) return;
                const out = make('div'), film = make('iframe');
                out.className = 'film';
                film.allow = 'fullscreen; picture-in-picture; encrypted-media';
                film.allowFullscreen = true;
                film.referrerPolicy = 'strict-origin-when-cross-origin';
                film.src = to.href;
                out.append(film);
                into.append(pair(from, out));
                return;
            }
            flow(from, into);
        };
        const tableOf = (from, into) => {
            const rows = [...from.rows].filter(r => shown(r));
            const across = Math.max(0, ...rows.map(r => r.cells.length));
            const role = from.getAttribute('role');
            // A table that only sets out the page, or holds one thing, is no table.
            if (role === 'presentation' || role === 'none' || across < 2 || from.querySelector('table') || rows.length < 2 && !from.querySelector('th')) {
                for (const row of rows) for (const cell of row.cells) if (stays(cell)) flow(cell, into);
                return;
            }
            const out = make('table'), box = make('div'), head = make('thead'), body = make('tbody');
            for (const row of rows) {
                const line = make('tr');
                for (const cell of row.cells) {
                    if (!shown(cell)) continue;
                    const to = make(cell.localName === 'th' ? 'th' : 'td');
                    if (cell.colSpan > 1) to.colSpan = Math.min(cell.colSpan, 100);
                    if (cell.rowSpan > 1) to.rowSpan = Math.min(cell.rowSpan, 1000);
                    flow(cell, to);
                    line.append(loosen(to));
                }
                if (line.firstElementChild) (row.parentElement.localName === 'thead' ? head : body).append(pair(row, line));
            }
            if (from.caption && words(from.caption)) {
                const caption = make('caption');
                span(from.caption, caption);
                out.append(caption);
            }
            if (head.firstElementChild) out.append(head);
            out.append(body);
            if (empty(out)) return;
            box.className = 'wide';
            box.append(out);
            into.append(box);
        };

        const out = make('div');
        if (top.lead) {
            const from = top.lead.closest('figure') || top.lead;
            if (from.localName === 'figure') {
                blockOf(from, 'figure', out);
            } else {
                const pic = picture(from);
                if (pic && pic.className !== 'small') out.append(pair(from, pic));
            }
        }
        for (const root of article.roots) {
            const name = root.localName;
            if (/^(div|section|article|main|body|td|form|center)$/.test(name) || root.shadowRoot || name.includes('-')) flow(root, out);
            else if (stays(root)) name === 'p' ? flow(root, out) : blockOf(root, name, out);
        }
        // A heading or a rule with nothing after it.
        for (let last = out.lastElementChild; last && (HEADINGS.has(last.localName) || last.localName === 'hr'); last = out.lastElementChild) last.remove();
        while (out.firstElementChild && out.firstElementChild.localName === 'hr') out.firstElementChild.remove();
        return { out, ids, pairs: pairs.filter(([, to]) => out.contains(to)) };
    };

    // ----- Showing it -----

    const STYLE = `
dialog { position: fixed; inset: 0; box-sizing: border-box; width: 100%; height: 100%; max-width: none; max-height: none; margin: 0; padding: 0; border: 0; outline: none; overflow: hidden; background: none; color: var(--ink); }
dialog::backdrop { background: none; }
.back { position: absolute; inset: 0; background: var(--back); }
.scroll { position: absolute; inset: 0; overflow-x: hidden; overflow-y: scroll; overscroll-behavior: contain; outline: none; background: var(--back); }
.white { --back: rgb(230, 230, 230); --paper: rgb(255, 255, 255); --ink: rgb(26, 26, 26); --link: rgb(65, 110, 210); --quiet: rgba(0, 0, 0, .65); --quote: rgba(0, 0, 0, .65); --deck: rgba(27, 27, 27, .65); --bar: rgb(230, 230, 230); --cell: rgb(216, 216, 216); --head: rgba(0, 0, 0, .025); --shade: 0 6px 12px 3px rgba(0, 0, 0, .2); color-scheme: light; }
.sepia { --back: rgb(224, 216, 200); --paper: rgb(248, 241, 227); --ink: rgb(79, 50, 28); --link: rgb(209, 150, 0); --quiet: rgba(79, 50, 28, .9); --quote: rgb(140, 112, 79); --deck: rgba(79, 50, 28, .72); --bar: rgba(154, 128, 92, .25); --cell: rgb(230, 218, 202); --head: rgba(154, 128, 92, .06); --shade: 0 6px 12px 3px rgba(0, 0, 0, .2); color-scheme: light; }
.gray { --back: rgb(50, 50, 51); --paper: rgb(74, 74, 77); --ink: rgb(217, 217, 217); --link: rgb(90, 200, 250); --quiet: rgba(255, 255, 255, .7); --quote: rgba(255, 255, 255, .6); --deck: rgba(255, 255, 255, .65); --bar: rgba(255, 255, 255, .15); --cell: rgb(106, 106, 106); --head: rgba(255, 255, 255, .035); --shade: 0 6px 12px 3px rgba(0, 0, 0, .27); color-scheme: dark; }
.night { --back: rgb(0, 0, 0); --paper: rgb(18, 18, 18); --ink: rgb(176, 176, 176); --link: rgb(90, 200, 250); --quiet: rgba(255, 255, 255, .67); --quote: rgba(255, 255, 255, .6); --deck: rgba(185, 185, 185, .9); --bar: rgba(255, 255, 255, .15); --cell: rgb(50, 50, 50); --head: rgba(255, 255, 255, .045); --shade: 0 0 0 1px rgb(39, 39, 39); color-scheme: dark; }
.sheet { position: relative; box-sizing: border-box; width: var(--wide); margin: 22px auto calc(var(--window) * .4); padding: 53px 70px 63px; background: var(--paper); box-shadow: var(--shade); font: var(--size) / var(--line) var(--face); text-align: start; overflow-wrap: break-word; }
.plain .scroll { background: var(--paper); }
.plain .sheet { width: auto; max-width: calc(var(--wide) - 100px); margin: 0 auto calc(var(--window) * .4); padding: 44px 20px 0; box-shadow: none; }
.probe { position: absolute; visibility: hidden; height: 0; width: var(--wide); font: var(--size) / var(--line) var(--face); }
h1 { margin: 0 0 3px; font-size: 1.95552em; line-height: 1.2141em; font-weight: bold; }
.plain h1 { font-size: 1.5558em; }
.plain.broad h1 { font-size: 1.95552em; }
.deck { margin: .3em 0 .4em; font-size: 1.2em; line-height: 1.4em; color: var(--deck); }
.by { margin: 0; }
.dot { margin: 0 .25em; }
.article { margin-top: 1.45em; }
.article > :first-child { margin-top: 0; }
p, ul, ol, dl, blockquote, figure, .film, img, video, audio, .wide, hr { margin: 1em 0; }
h2, h3, h4, h5, h6 { font-weight: bold; line-height: 1.2141em; }
h2 { font-size: 1.43em; margin: .76em 0 .82em; }
h3 { font-size: 1.25em; margin: .98em 0 1.1em; }
h4, h5, h6 { font-size: 1em; margin: 1.4em 0 1em; }
h2 + h3, h2 + h2, h3 + h4 { margin-top: 0; }
a { color: var(--link); text-decoration: none; }
a:hover { text-decoration: underline; }
a:focus-visible { outline: 2px solid var(--link); outline-offset: 2px; border-radius: 2px; }
ul, ol { padding-inline-start: 40px; }
li > ul, li > ol { margin: 0; }
li > p:first-child { margin-top: 0; }
li > p:last-child { margin-bottom: 0; }
dt { font-weight: bold; }
dd { margin-inline-start: 40px; }
blockquote { margin-inline: 2px 0; padding-inline-start: 16px; border-inline-start: 3px solid var(--bar); color: var(--quote); }
blockquote > :first-child { margin-top: 0; }
blockquote > :last-child { margin-bottom: 0; }
figure > * { margin: 0; }
figure > * + * { margin-top: 12px; }
figure > p, figcaption, caption { font-size: .75em; line-height: 1.6em; color: var(--quiet); text-align: start; }
caption { padding-bottom: .6em; }
img, video { display: block; max-width: 100%; height: auto; margin-inline: auto; }
img.small { display: inline; margin: 0; }
audio { display: block; width: 100%; }
.film { aspect-ratio: 16 / 9; }
.film iframe { display: block; width: 100%; height: 100%; border: 0; }
hr { height: 1px; border: 0; background: var(--cell); }
.wide { overflow-x: auto; }
pre { margin: 0; padding: 16px 0; font: .87em / 1.4em var(--mono); white-space: pre; }
code, kbd { font-family: var(--mono); }
table { border-collapse: collapse; font-size: .9em; line-height: 1.6em; }
th, td { padding: 6px 8px; border: 1px solid var(--cell); text-align: start; vertical-align: middle; }
th { background: var(--head); text-align: center; font-weight: bold; }
td > :first-child, th > :first-child { margin-top: 0; }
td > :last-child, th > :last-child { margin-bottom: 0; }
sub, sup { font-size: .75em; line-height: 0; }
mark { background: rgba(255, 214, 10, .4); color: inherit; }
:lang(ja), :lang(zh), :lang(ko) { word-break: normal; line-break: strict; }
@media print {
  dialog { position: absolute; height: auto; overflow: visible; }
  .back { display: none; }
  .scroll { position: static; overflow: visible; background: none; transform: none !important; }
  .sheet, .plain .sheet { width: auto; max-width: none; margin: 0; padding: 0; background: none; box-shadow: none; zoom: 1; color: black; }
  img, figure, blockquote, table { break-inside: avoid; }
  h1, h2, h3, h4 { break-after: avoid; }
}`;
    /// While it shows, printing the page prints it alone.
    const PRINT = '@media print { html { background: none !important; } body { display: none !important; } }';

    /// Safari's spring for it: mass 1, stiffness 250, damping 27. How far it is after `t` seconds.
    const spring = t => {
        const decay = 27 / 2, turn = Math.sqrt(250 - decay * decay);
        return 1 - Math.exp(-decay * t) * (Math.cos(turn * t) + decay / turn * Math.sin(turn * t));
    };
    const curve = (seconds, most) => {
        const steps = Math.ceil(seconds * 60);
        const at = Array.from({ length: steps + 1 }, (_, n) => Math.min(spring(n * seconds / steps), most).toFixed(5));
        at[steps] = '1';
        return `linear(${at.join(',')})`;
    };
    /// It is still after this long going up; going down it is out of sight after the second.
    const UP = 0.7, DOWN = 0.32;

    let view = null;
    /// What every call answers: whether the page can be read, and whether it is being.
    const state = can => ({ can, open: !!view });

    const scrollerOf = el => {
        for (let at = parentOf(el); at && at !== document.body && at !== document.documentElement; at = parentOf(at)) {
            if (at.scrollHeight > at.clientHeight + 1 && /auto|scroll/.test(getComputedStyle(at).overflowY)) return at;
        }
        return document.scrollingElement || document.documentElement;
    };
    /// The block being read: the first of `which` side of the pairs that is in view, how far its top
    /// is from the top and how tall it is.
    const reading = which => {
        for (const pair of view.pairs) {
            const box = pair[which].getBoundingClientRect();
            if (box.height > 0 && box.bottom > 1) return { pair, top: box.top, height: box.height };
        }
        return null;
    };
    /// Brings the other side of `at` to the same place.
    const bring = (at, which) => {
        const to = at.pair[which], box = to.getBoundingClientRect();
        const wanted = at.top < 0 ? at.top * box.height / at.height : at.top;
        const pane = which ? view.scroll : scrollerOf(to);
        pane.scrollBy({ top: box.top - wanted, behavior: 'instant' });
    };

    /// Whether there is room for the sheet and the back beside it.
    const fit = () => {
        if (!view || !view.dialog.open) return;
        const room = view.scroll.clientWidth, wide = view.probe.getBoundingClientRect().width;
        const plain = room < wide + 120 * view.undo;
        view.dialog.classList.toggle('plain', plain);
        view.dialog.classList.toggle('broad', plain && room > 640 * view.undo);
    };
    /// Mako's own letters, which no computer has: handed over with the script, as a page may
    /// refuse those that come from an address. They are the page's only while it is being read.
    let given = [];
    /// An engine from before `fromBase64` goes through it a letter at a time, in a loop: `from` takes
    /// a tenth of a second over it, with the page held.
    const unpacked = file => {
        if (Uint8Array.fromBase64) return Uint8Array.fromBase64(file);
        const text = atob(file), bytes = new Uint8Array(text.length);
        for (let i = 0; i < text.length; i++) bytes[i] = text.charCodeAt(i);
        return bytes;
    };
    const letters = ({ name, faces }) => {
        if (given.length) return;
        given = faces.map(([weight, style, file]) => new FontFace(name, unpacked(file), { weight, style }));
        for (const face of given) document.fonts.add(face);
    };
    const takeBack = () => {
        for (const face of given) document.fonts.delete(face);
        given = [];
    };

    /// Dresses it as `look` says: the theme, the letters and their size.
    const dress = look => {
        const { dialog, scroll, sheet, probe } = view;
        const before = dialog.open && !dialog.classList.contains(look.theme) && getComputedStyle(scroll).backgroundColor;
        for (const theme of ['white', 'sepia', 'gray', 'night']) dialog.classList.toggle(theme, theme === look.theme);
        view.undo = 1 / (look.page || 1);
        const set = (name, value) => dialog.style.setProperty(name, value);
        set('--face', look.face);
        set('--mono', 'Consolas, "Cascadia Mono", monospace');
        set('--wide', look.wide);
        set('--size', `${look.size}px`);
        set('--line', `${look.line}px`);
        set('--window', `${look.window}px`);
        sheet.style.zoom = probe.style.zoom = view.undo;
        fit();
        // The paper and the letters change at once; only what is behind them goes from one to the other.
        if (before) scroll.animate([{ backgroundColor: before }, {}], { duration: 200, easing: 'cubic-bezier(.25, .58, .42, 1)' });
    };

    const open = look => {
        if (view) return style(look);
        // A page being translated gives its own words, and what is made of them is translated here.
        const again = globalThis.sonariTranslate?.pause();
        try {
            return lift(look);
        } finally {
            again?.();
        }
    };

    const lift = look => {
        const article = find();
        if (!article) return state(false);
        const top = over(article);
        const made = build(article, top);
        if (!made.pairs.length) return state(false);

        const host = make('div');
        for (const [name, value] of [['all', 'initial'], ['display', 'block']]) host.style.setProperty(name, value, 'important');
        const root = host.attachShadow({ mode: 'closed' });
        const sheetOf = css => {
            const made = new CSSStyleSheet();
            made.replaceSync(css);
            return made;
        };
        root.adoptedStyleSheets = [sheetOf(STYLE)];
        const dialog = make('dialog'), back = make('div'), scroll = make('div'), sheet = make('main'), probe = make('div'), title = make('h1');
        back.className = 'back';
        scroll.className = 'scroll';
        scroll.tabIndex = 0;
        sheet.className = 'sheet';
        probe.className = 'probe';
        made.out.className = 'article';
        title.append(top.title);
        sheet.append(title);
        if (top.deck) {
            const deck = make('p');
            deck.className = 'deck';
            deck.append(top.deck);
            sheet.append(deck);
        }
        if (top.by || top.date) {
            const by = make('p');
            by.className = 'by';
            by.append(top.by);
            if (top.by && top.date) {
                const dot = make('span');
                dot.className = 'dot';
                dot.append('\u2022');
                by.append(' ', dot, ' ');
            }
            by.append(top.date);
            sheet.append(by);
        }
        sheet.append(made.out);
        const from = article.roots[0];
        sheet.dir = getComputedStyle(from).direction;
        const tongue = from.closest('[lang]');
        if (tongue) sheet.lang = tongue.lang;
        scroll.append(probe, sheet);
        dialog.append(back, scroll);
        root.append(dialog);

        const print = sheetOf(PRINT);
        const resized = new ResizeObserver(fit);
        view = { host, dialog, back, scroll, sheet, probe, print, resized, pairs: made.pairs, undo: 1 };
        const page = reading(0);
        // Its own keys and clicks are not the page's.
        for (const what of ['keydown', 'keyup', 'keypress', 'click', 'auxclick', 'dblclick', 'mousedown', 'mouseup', 'mousemove', 'pointerdown', 'pointerup', 'pointermove', 'wheel', 'touchstart', 'touchmove', 'touchend']) {
            dialog.addEventListener(what, e => e.stopPropagation(), { passive: true });
        }
        // Esc is Sonari's: it closes it with its motion.
        dialog.addEventListener('cancel', e => e.preventDefault());
        // A link to another place of the article goes there in it.
        dialog.addEventListener('click', e => {
            const a = e.target.closest('a[href]');
            if (!a || !a.hash || elsewhere(a)) return;
            const to = made.ids.get(decodeURIComponent(a.hash.slice(1)));
            if (!to) return;
            e.preventDefault();
            to.scrollIntoView({ block: 'start', behavior: view && view.still ? 'instant' : 'smooth' });
        });
        document.documentElement.append(host);
        document.adoptedStyleSheets = [...document.adoptedStyleSheets, print];
        document.addEventListener('toggle', raise, true);
        dress(look);
        dialog.showModal();
        scroll.focus({ preventScroll: true });
        resized.observe(scroll);
        fit();
        // Where the page was being read, unless that is its top.
        if (page && page.pair !== view.pairs[0] || page && page.top < 0) bring(page, 1);
        view.still = look.still;
        if (!look.still) {
            const timing = { duration: UP * 1000, fill: 'none' };
            back.animate([{ opacity: 0 }, { opacity: 1 }], { ...timing, easing: curve(UP, 1) });
            scroll.animate([{ transform: `translateY(${Math.max(look.window * view.undo, innerHeight)}px)` }, { transform: 'none' }], { ...timing, easing: curve(UP, 2) });
        }
        return state(true);
    };

    /// A dialog of the page's that opens later goes under it.
    const raise = e => {
        if (!view || e.newState !== 'open' || e.target === view.host || !view.dialog.open) return;
        const { scroll, dialog } = view, at = scroll.scrollTop;
        dialog.close();
        dialog.showModal();
        scroll.scrollTop = at;
        scroll.focus({ preventScroll: true });
    };

    const close = still => {
        if (!view) return state(!!find());
        const { host, dialog, back, scroll, print, resized } = view;
        const at = reading(1);
        if (at) bring(at, 0);
        view = null;
        resized.disconnect();
        document.removeEventListener('toggle', raise, true);
        document.adoptedStyleSheets = document.adoptedStyleSheets.filter(s => s !== print);
        const end = () => {
            dialog.close();
            host.remove();
            if (!view) takeBack();
        };
        if (still) {
            end();
            return state(true);
        }
        for (const running of [...back.getAnimations(), ...scroll.getAnimations()]) running.cancel();
        const travel = Math.max(innerHeight, scroll.clientHeight) + 40;
        const timing = { duration: DOWN * 1000, fill: 'forwards' };
        back.animate([{ opacity: 1 }, { opacity: 0 }], { ...timing, easing: curve(DOWN, 1) });
        scroll.animate([{ transform: 'none' }, { transform: `translateY(${travel}px)` }], { ...timing, easing: curve(DOWN, 1) }).finished.then(end, end);
        return state(true);
    };

    const style = look => {
        if (!view) return state(!!find());
        const at = view.scroll.scrollTop > 0 ? reading(1) : null;
        dress(look);
        if (at) bring(at, 1);
        return state(true);
    };

    /// Looks for an article after `wait` milliseconds, when the page has nothing better to do.
    const look = async wait => {
        if (wait) await new Promise(done => setTimeout(done, wait));
        await new Promise(done => requestIdleCallback(done, { timeout: 1200 }));
        return state(!!view || !!find());
    };

    globalThis.sonariReader = { look, open, close, style, letters, sheet: () => view && view.sheet };
})();
