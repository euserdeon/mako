// Puts the inspector together into `ui.zip`: WebKit's page without its pictures, tests and old
// protocols, our adapter in front, and a protocol with only the commands the adapter has.
//
//     node pack.mjs <WebKit>/Source/WebInspectorUI/UserInterface <a folder to work in>
//
// WebKit's branch is safari-7626.1.17.18-branch, Safari 27.3.1's. Its code is BSD, and every file
// keeps its notice; its pictures have no licence and stay out: `icons.mjs` draws ours.
import fs from "node:fs"; import path from "node:path"; import vm from "node:vm"; import zlib from "node:zlib";
import icons from "./icons.mjs";
const here = path.dirname(new URL(import.meta.url).pathname.replace(/^\/(\w:)/, "$1"));
const [from, work] = process.argv.slice(2).map((p) => path.resolve(p));
if (!work || !fs.existsSync(path.join(from, "Main.html"))) throw new Error("node pack.mjs <UserInterface> <work folder>");
const to = path.join(work, "ui");
fs.rmSync(to, {recursive: true, force: true});
for (const dir of ["Base", "Controllers", "External", "Models", "Protocol", "Proxies", "Views", "Workers", "NonMinified"])
    fs.cpSync(path.join(from, dir), path.join(to, dir), {recursive: true, filter: (f) => !/Protocol[\\/]Legacy|\.gitignore$/.test(f)});
fs.cpSync(path.join(here, "adapter"), path.join(to, "Mako"), {recursive: true});
fs.mkdirSync(path.join(to, "Images"));
for (const [name, text] of icons) fs.writeFileSync(path.join(to, "Images", name), text);
const files = fs.readdirSync(path.join(to, "Mako")).filter((f) => f.endsWith(".js"));
const LAST = "late.js", order = ["cdp.js", "host.js", ...files.filter((f) => !["cdp.js", "host.js", LAST].includes(f))];
// The commands there are, by running the adapter without a page.
const box = vm.createContext({console, document: {}, window: {}});
for (const f of order) vm.runInContext(fs.readFileSync(path.join(to, "Mako", f), "utf8"), box);
const has = new Set(Object.keys(vm.runInContext("Mako.commands", box)));
const lines = fs.readFileSync(path.join(from, "Protocol/Legacy/macOS/27.3/InspectorBackendCommands.js"), "utf8").split("\n");
const domains = new Set([...has].map((c) => c.split(".")[0])), out = [], seen = new Set;
// A thing kept in files has a version, whoever answers for it: a recording has no command of its own.
for (const line of lines) { const versioned = /registerVersion\("(\w+)"/.exec(line); if (versioned) domains.add(versioned[1]); }
for (const line of lines) {
    const m = /^InspectorBackend\.(\w+)\("([\w.]+)"(?:, (null|\[[^\]]*\]))?/.exec(line);
    const alias = /^InspectorBackend\.register(\w+)Dispatcher/.exec(line);
    if (alias) { if (domains.has(alias[1])) out.push(line); continue; }
    if (!m) { if (/^(\/\*| \*|\/\/)/.test(line) && !out.some((l) => l.startsWith("InspectorBackend"))) out.push(line); continue; }
    const [, what, name, targets] = m, domain = name.split(".")[0];
    if (what === "registerEnum") { if (!seen.has("domain" + domain)) { seen.add("domain" + domain); if (!domains.has(domain)) out.push(`InspectorBackend.registerDomain("${domain}", []);`); } out.push(line); continue; }
    if (what === "registerDomain") { seen.add("domain" + domain); out.push(domains.has(domain) ? line.replace(/\[.*\]/, '["page"]') : `InspectorBackend.registerDomain("${domain}", []);`); continue; }
    if (what === "activateDomain") { if (domains.has(domain)) out.push(`InspectorBackend.activateDomain("${domain}", ["page"]);`); continue; }
    if (!domains.has(domain)) continue;
    if (what === "registerCommand" && !has.has(name)) continue;
    if (/^register(Command|Event)$/.test(what)) { if (targets !== "null" && targets && !targets.includes('"page"')) continue; if (seen.has(what + name)) continue; seen.add(what + name); }
    out.push(line);
}
fs.writeFileSync(path.join(to, "Protocol/InspectorBackendCommands.js"), out.join("\n"));
let page = fs.readFileSync(path.join(from, "Main.html"), "utf8").replace(/^.*(?:Debug|Test)\/.*\n/gm, "");
page = page.replace(/^.*WebKitAdditions\/.*\n/gm, "");
// Which arguments the built-in functions take: ours to make, later.
fs.writeFileSync(path.join(to, "Models/NativeFunctionParameters.js"), "WI.NativeConstructorFunctionParameters = {};\nWI.NativePrototypeFunctionParameters = {};\n");
// Names only Apple's engine knows, for what this one has.
const NAMES = [[/-webkit-system-font/g, '"Mako iPanema", "Mako Sans", system-ui'], [/\bMenlo\b/g, '"DejaVu Sans Mono", Consolas'], [/-apple-system-control-accent/g, "var(--mako-accent, AccentColor)"],
    [/-apple-system-selected-content-background/g, "var(--mako-accent, AccentColor)"], [/-apple-system-alternate-selected-text/g, "white"], [/-apple-system-selected-text-background/g, "Highlight"]];
const walk = (d) => fs.readdirSync(d, {withFileTypes: true}).flatMap((e) => e.isDirectory() ? walk(path.join(d, e.name)) : [path.join(d, e.name)]);
for (const f of walk(to).filter((f) => f.endsWith(".css"))) {
    const was = fs.readFileSync(f, "utf8"), now = NAMES.reduce((t, [a, b]) => t.replace(a, b), was);
    if (now !== was) fs.writeFileSync(f, now);
}
const missing = [...page.matchAll(/(?:src|href)="([^"]+)"/g)].map((m) => m[1]).filter((f) => !fs.existsSync(path.join(to, f)));
page = page.replace("<head>", '<head>\n    <script>var WI = {};</script>').replace(/(\s*<script src="Base\/WebInspector\.js"><\/script>)/, (all) => all + order.map((f) => `\n    <script src="Mako/${f}"></script>`).join(""));
page = page.replace("<script>var WI = {};</script>", '<script src="words.js"></script>');
page = page.replace("</head>", `    <script src="Mako/${LAST}"></script>\n</head>`);
// The keys are this computer's, the looks the Mac's.
page = page.replace("<body>", '<body class="mac-platform tahoe">');
fs.writeFileSync(path.join(to, "Main.html"), page);
console.log("commands in the adapter:", has.size, "| not in the protocol:", [...has].filter((c) => !seen.has("registerCommand" + c)).join(" "), "| files missing:", missing.join(" "));
// Where this engine does otherwise than Apple's: [file, what it says, what it has to say].
const PATCHES = [
    // The mouse that leaves the page says where it last was in it, not where it went.
    ["Views/DOMTreeOutline.js", "if (nodeUnderMouse && this.element.contains(nodeUnderMouse))\n            return;\n\n        if (this._previousHoveredElement) {\n            this._previousHoveredElement.hovered = false;", "if (event.relatedTarget && nodeUnderMouse && this.element.contains(nodeUnderMouse))\n            return;\n\n        if (this._previousHoveredElement) {\n            this._previousHoveredElement.hovered = false;"],
    // The time is told by the events themselves, with or without a timeline to put them in.
    ["Controllers/TimelineManager.js", "if (!this._activeRecording)\n            return 0;\n\n        return this._activeRecording.computeElapsedTime(timestamp);", "return this._activeRecording ? this._activeRecording.computeElapsedTime(timestamp) : timestamp || NaN;"],
    // There is no inspector of the inspector.
    ["Views/SettingsTabContentView.js", /let diagnosticsGroup = experimentalSettingsView\.[^]*?addSeparator\(\);\n/, ""],
    // Only what this engine can turn off is offered.
    ["Views/OverrideDeviceSettingsPopover.js", "for (let group of settingsGroups) {", "for (let group of settingsGroups.filter(({settings}) => settings.some(({setting}) => setting in Mako.turns))) {"],
];
for (const [file, was, now] of PATCHES) {
    const f = path.join(to, file), text = fs.readFileSync(f, "utf8").replace(/\r\n/g, "\n");
    if (text.split(was).length !== 2) throw new Error(`${file}: ${text.split(was).length - 1} times`);
    fs.writeFileSync(f, text.replace(was, () => now));
}
// Our pictures are one drawing to a file, where WebKit has several in one: `X.svg#part` is `X-part.svg`.
const pictures = (text) => text.replace(/Images\/(\w+)(?:@2x)?\.(?:svg|png)(?:#([\w-]+))?/g, (all, name, part) => `Images/${name}${part && part !== "root" ? "-" + part : ""}.svg`);
// One page, one script, one style: hundreds of small files would each be asked of the host.
const parts = (re) => [...page.matchAll(re)].map((m) => m[1]);
const styles = parts(/<link rel="stylesheet" href="([^"]+)">/g);
const scripts = [...page.matchAll(/<script(?: src="([^"]+)")?>([^<]*)<\/script>/g)].filter((m) => m[1] !== "words.js").map((m) => m[1] === "Protocol/LoadInspectorBackendCommands.js" ? {src: "Protocol/InspectorBackendCommands.js"} : m[1] ? {src: m[1]} : {text: m[2]});
const pack = path.join(work, "pack"); fs.rmSync(pack, {recursive: true, force: true}); fs.mkdirSync(pack);
const read = (f) => pictures(fs.readFileSync(path.join(to, f), "utf8").replace(/^\uFEFF/, ""));
// Ours first, for what no rule of WebKit's says, and last, for what this engine does otherwise.
fs.writeFileSync(path.join(pack, "Main.css"), fs.readFileSync(path.join(here, "first.css"), "utf8") + styles.map((f) => read(f).replace(/url\((["']?)\.\.\/Images\//g, "url($1Images/")).join("\n") + fs.readFileSync(path.join(here, "last.css"), "utf8"));
fs.writeFileSync(path.join(pack, "Main.js"), scripts.map((s) => s.src ? `// ${s.src}\n${read(s.src)}` : s.text).join("\n;\n"));
for (const d of ["Images", "Workers"]) fs.cpSync(path.join(to, d), path.join(pack, d), {recursive: true});
const asked = new Set(["Main.css", "Main.js"].flatMap((f) => [...fs.readFileSync(path.join(pack, f), "utf8").matchAll(/Images\/([\w-]+\.svg)/g)].map((m) => m[1])));
const undrawn = [...asked].filter((name) => !icons.has(name)), unused = [...icons.keys()].filter((name) => !asked.has(name));
if (undrawn.length) throw new Error("no drawing for " + undrawn.join(" "));
for (const name of unused) fs.rmSync(path.join(pack, "Images", name));
console.log("pictures", asked.size, "| nobody asks for:", unused.join(" "));
// What it says is Mako's to say, in each language. The host answers `words.js` with the one Sonari speaks.
const words = path.join(here, "../../../../shell-core/src/i18n/inspector");
fs.mkdirSync(path.join(pack, "Words"));
for (const f of fs.readdirSync(words).filter((f) => f.endsWith(".json"))) {
    const [language, country] = f.slice(0, -5).split("_");
    fs.writeFileSync(path.join(pack, "Words", `${language}-${country.toUpperCase()}.js`), `var localizedStrings = ${JSON.stringify(JSON.parse(fs.readFileSync(path.join(words, f), "utf8")))};\n`);
}
fs.mkdirSync(path.join(pack, "External/Esprima"), {recursive: true}); fs.copyFileSync(path.join(to, "External/Esprima/esprima.js"), path.join(pack, "External/Esprima/esprima.js"));
const csp = page.match(/<meta http-equiv="Content-Security-Policy"[^>]*>/)[0].replace('content="', `content="default-src 'none'; img-src 'self' data: blob:; connect-src 'self' data: blob:; worker-src 'self' blob:; `).replace(/media-src \* blob:/, "media-src data: blob:").replace(/font-src \* blob:/, "font-src 'self' data: blob:");
const body = page.slice(page.indexOf("<body"));
fs.writeFileSync(path.join(pack, "Main.html"), `<!DOCTYPE html>\n<html>\n<head>\n<meta charset="utf-8">\n${csp}\n<link rel="stylesheet" href="Main.css">\n<script src="words.js"></script>\n<script src="Main.js"></script>\n</head>\n${body}`);
console.log("styles", styles.length, "scripts", scripts.length);
// A zip with no dates in it: the same files make the same bytes.
const parted = [], index = []; let at = 0;
const inside = walk(pack).map((f) => path.relative(pack, f).replaceAll("\\", "/")).sort();
for (const name of inside) {
    const raw = fs.readFileSync(path.join(pack, name)), small = zlib.deflateRawSync(raw, {level: 9}), title = Buffer.from(name);
    const about = Buffer.alloc(26); // version, flags, method, time, date, crc, sizes, name's length, extra's
    about.writeUInt16LE(20, 0); about.writeUInt16LE(0x800, 2); about.writeUInt16LE(8, 4); about.writeUInt16LE(0x21, 8);
    about.writeUInt32LE(zlib.crc32(raw), 10); about.writeUInt32LE(small.length, 14); about.writeUInt32LE(raw.length, 18); about.writeUInt16LE(title.length, 22);
    const end = Buffer.alloc(14); end.writeUInt32LE(at, 10); // comment's length, disk, attributes, where it is
    parted.push(Buffer.from("PK\x03\x04"), about, title, small);
    index.push(Buffer.from("PK\x01\x02\x14\x00", "latin1"), about, end, title);
    at += 30 + title.length + small.length;
}
const list = Buffer.concat(index), last = Buffer.alloc(18);
last.writeUInt16LE(inside.length, 4); last.writeUInt16LE(inside.length, 6); last.writeUInt32LE(list.length, 8); last.writeUInt32LE(at, 12);
fs.writeFileSync(path.join(here, "ui.zip"), Buffer.concat([...parted, list, Buffer.from("PK\x05\x06"), last]));
console.log("ui.zip", inside.length, "files,", Math.round(fs.statSync(path.join(here, "ui.zip")).size / 1024), "KB");
