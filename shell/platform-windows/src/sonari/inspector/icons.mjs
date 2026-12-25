// The Web Inspector's icons, drawn for Mako. WebKit's have no open licence and are not used: these
// have their names and their sizes, for its interface to find them.
//
// `X.svg#part` of the interface is the file `X-part.svg` here, one drawing to a file.
const icons = new Map;
const svg = (box, inside, about = "") => `<svg xmlns="http://www.w3.org/2000/svg" id="root" viewBox="${box}"${about}>${inside}</svg>\n`;
/// Lines in the colour of the text around, one pixel wide.
const LINES = ' fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"';
const size = (box) => { const [, , w, h] = box.split(" "); return ` width="${w}" height="${h}"`; };
const lines = (box, names) => { for (const [name, inside] of Object.entries(names)) icons.set(name, svg(box, inside, LINES)); };
/// With colours of their own, or those the page's style gives them.
const plain = (box, names, sized) => { for (const [name, inside] of Object.entries(names)) icons.set(name, svg(box, inside, sized ? size(box) : "")); };
const p = (d, more = "") => `<path d="${d}"${more}/>`, FULL = ' fill="currentColor" stroke="none"', f = (d, more = "") => p(d, FULL + more);
const c = (x, y, r, more = "") => `<circle cx="${x}" cy="${y}" r="${r}"${more}/>`, dot = (x, y, r = 0.8) => c(x, y, r, FULL);
const r = (x, y, w, h, round = 0, more = "") => `<rect x="${x}" y="${y}" width="${w}" height="${h}"${round ? ` rx="${round}"` : ""}${more}/>`, block = (x, y, w, h, round = 0, more = "") => r(x, y, w, h, round, FULL + more);
const g = (inside, more) => `<g ${more}>${inside}</g>`;

// ----- The tabs, the toolbars and the buttons -----
const EYE = p("M1 5.5Q4 1.2 8 1.2t7 4.3Q12 9.8 8 9.8T1 5.5z"), PANEL = r(1.5, 2.5, 13, 11, 2);
const COIN = p("M2.5 4v8c0 1.2 2.5 2.1 5.5 2.1s5.5-.9 5.5-2.1V4") + `<ellipse cx="8" cy="4" rx="5.5" ry="2.1"/>`;
const CUBE = p("M8 1.8 13.5 4.9v6.2L8 14.2l-5.5-3.1V4.9zM2.5 4.9 8 8l5.5-3.1M8 8v6.2"), GLASS = c(6.8, 6.8, 4.3) + p("m10 10 3.8 3.8");
const TRIANGLE = p("M8 2.2 14.3 13.4H1.7z"), MARKUP = "M5.5 4 1.8 8l3.7 4M10.5 4l3.7 4-3.7 4";
lines("0 0 16 16", {
    AppearanceOverride: c(8, 8, 5.7) + f("M8 2.3a5.7 5.7 0 0 1 0 11.4z"),
    ArrowUp: p("M8 13V3.2M4.2 7 8 3.2 11.8 7"),
    Audit: p("m2 3.9 1.2 1.2 2-2.4M2 8.4l1.2 1.2 2-2.4M2 12.9l1.2 1.2 2-2.4M7.8 4H14M7.8 8.5H14M7.8 13H14"),
    Begin: p("M3 3v10M6 8h7.2M10.4 5.2 13.2 8l-2.8 2.8"),
    Bind: p("m6.6 9.4 2.8-2.8M7.2 4.6l1.6-1.6a2.9 2.9 0 0 1 4.2 4.2l-1.6 1.6M8.8 11.4 7.2 13A2.9 2.9 0 0 1 3 8.8l1.6-1.6"),
    CSSVariable: block(1.5, 3.5, 13, 9, 2.5) + p("M4.3 8h2.4M9.3 8h2.4", ' stroke="white" stroke-width="1.4"'),
    Camera: p("M2.9 4.8h2L6 3.1h4l1.1 1.7h2a1.3 1.3 0 0 1 1.3 1.3v5.6a1.3 1.3 0 0 1-1.3 1.3H2.9a1.3 1.3 0 0 1-1.3-1.3V6.1a1.3 1.3 0 0 1 1.3-1.3z") + c(8, 8.7, 2.4),
    CanvasOverview: r(2, 2, 5, 5, 1) + r(9, 2, 5, 5, 1) + r(2, 9, 5, 5, 1) + r(9, 9, 5, 5, 1),
    Clip: p("M4.5 1.5v10h10M1.5 4.5h10v10"),
    CloseLarge: p("m3.5 3.5 9 9M12.5 3.5l-9 9"),
    Compare: r(1.5, 3, 5, 10, 1) + r(9.5, 3, 5, 10, 1) + p("M8 1.5v13", ' stroke-dasharray="1.5 1.8"'),
    Computer: r(1.5, 2.5, 13, 8.5, 1.5) + p("M8 11v2.5M5 13.5h6"),
    Console: r(1.5, 2.5, 13, 11, 2) + p("m4 6 2 2-2 2M7.8 10.2H11"),
    ConsoleImage: r(1.5, 2.5, 13, 11, 1.5) + c(5.2, 6, 1.2) + p("m2 11.8 3.4-3 2.2 2 3.2-3.6 3.6 3.8"),
    Copy: r(5.5, 5.5, 8, 8, 1.5) + p("M3.8 10.5h-.3a1 1 0 0 1-1-1v-6a1 1 0 0 1 1-1h6a1 1 0 0 1 1 1v.3"),
    Crosshair: c(8, 8, 5) + p("M8 1v4.2M8 10.8V15M1 8h4.2M10.8 8H15"),
    CubicBezier: block(1.5, 1.5, 13, 13, 2.5) + p("M4 12C9 12 7 4 12 4", ' stroke="white" stroke-width="1.4"'),
    Device: r(1.5, 2.5, 9, 11, 1.5) + p("M12.3 5.5h1.2a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1h-1.2M5 11.5h2"),
    DockBottom: PANEL + block(3, 9, 10, 3, 0.8), DockLeft: PANEL + block(3, 4, 3.4, 8, 0.8), DockRight: PANEL + block(9.6, 4, 3.4, 8, 0.8),
    DownloadArrow: p("M8 1.8v8.4M4.6 6.9 8 10.2l3.4-3.3M2.2 10.6v2.1a1.3 1.3 0 0 0 1.3 1.3h9a1.3 1.3 0 0 0 1.3-1.3v-2.1"),
    Elements: p(`${MARKUP}M9 3.4 7 12.6`),
    End: p("M13 3v10M2.8 8H10M7.2 5.2 10 8l-2.8 2.8"),
    Errors: p("M5.3 1.7h5.4l3.6 3.6v5.4l-3.6 3.6H5.3l-3.6-3.6V5.3zM8 4.8v3.9") + dot(8, 11),
    Execute: p("M9.2 1.5 3 9h4.3l-.7 5.5L13 7H8.6z"),
    Graphics: c(5.4, 5.4, 3.9) + r(6.6, 6.6, 7.6, 7.6, 1.2),
    HideConsoleDrawer: PANEL + p("M1.5 9.2h13M6.2 4.9 8 6.6l1.8-1.7"), ShowConsoleDrawer: PANEL + p("M1.5 9.2h13M6.2 6.6 8 4.9l1.8 1.7"),
    Layers: p("M8 1.8 14.3 5 8 8.2 1.7 5zM1.7 8 8 11.2 14.3 8M1.7 11 8 14.2l6.3-3.2"),
    Markup: p(MARKUP),
    NavigationItemGarbageCollect: p("M3.4 4.6 4.2 13a1.2 1.2 0 0 0 1.2 1.1h5.2a1.2 1.2 0 0 0 1.2-1.1l.8-8.4M2 4.6h12M6 4.4V3a1 1 0 0 1 1-1h2a1 1 0 0 1 1 1v1.4M9.9 8.1a2.1 2.1 0 1 0 .2 1.7M10.1 6.9l-.1 1.4-1.4-.1"),
    Network: p("M5 13V3.2M2.2 6 5 3.2 7.8 6M11 3v9.8M8.2 10l2.8 2.8 2.8-2.8"),
    NetworkHAR: p("M9.3 1.5H4.5A1.5 1.5 0 0 0 3 3v10a1.5 1.5 0 0 0 1.5 1.5h7A1.5 1.5 0 0 0 13 13V5.2zM9.3 1.5v3.7H13M6.3 12V8M4.9 9.3 6.3 8l1.4 1.3M9.8 8v4M8.4 10.7 9.8 12l1.4-1.3"),
    NetworkOverview: r(1.5, 2.5, 13, 11, 1.5) + p("M4 5.5h4M6 8h4.5M9 10.5h3"),
    Object: CUBE,
    Paint: p("M13.6 2.4 7.8 8.2M7.8 8.2a2.2 2.2 0 0 0-3 .3c-1.2 1.2-.6 3-2.7 4.4 2.6 1 4.8.6 6-.6a2.6 2.6 0 0 0 .3-3.4z"),
    Path: p("M3 12.5C3 6 13 10 13 3.5") + r(1.8, 11.3, 2.4, 2.4, 0, ' fill="currentColor"') + r(11.8, 2.3, 2.4, 2.4, 0, ' fill="currentColor"'),
    PathArc: p("M2.5 12.5a10 10 0 0 1 10-10") + dot(2.5, 12.5, 1.4) + dot(12.5, 2.5, 1.4),
    PathCurve: p("M2.5 12.5C2.5 4 13.5 12 13.5 3.5") + dot(2.5, 12.5, 1.4) + dot(13.5, 3.5, 1.4),
    PathEllipse: `<ellipse cx="8" cy="8" rx="6.3" ry="4.4"/>`,
    PathLineTo: p("m3.5 12.5 9-9") + dot(3.5, 12.5, 1.4) + dot(12.5, 3.5, 1.4),
    PathMoveTo: p("m3.5 12.5 7.6-7.6", ' stroke-dasharray="1.6 2"') + c(12.5, 3.5, 1.5) + dot(3.5, 12.5, 1.4),
    PathRect: r(2, 4, 12, 8),
    Pencil: p("m10.6 2.7 2.7 2.7L5.6 13l-3.4.8.8-3.4zM9.1 4.2l2.7 2.7"),
    Pipette: p("M9.3 4.1 3.7 9.7a1.8 1.8 0 0 0-.5 1l-.3 1.6-1 .9.9.9.9-1 1.6-.3a1.8 1.8 0 0 0 1-.5l5.6-5.6M8 2.8 13.2 8M10 4.8l1.6-1.9a1.7 1.7 0 0 1 2.4 0 1.7 1.7 0 0 1 0 2.4L12.1 7"),
    Pixels: r(2, 2, 12, 12, 1) + p("M6 2v12M10 2v12M2 6h12M2 10h12") + block(6, 6, 4, 4),
    PointInPath: p("M8 2.2 14 6.5l-2.3 7H4.3L2 6.5z") + dot(8, 8.4, 1.4),
    PointInStroke: p("M8 2.2 14 6.5l-2.3 7H4.3L2 6.5z") + dot(8, 13.5, 1.6),
    Printer: p("M4.5 5.5v-3a.7.7 0 0 1 .7-.7h5.6a.7.7 0 0 1 .7.7v3M4.5 11.5H3a1.3 1.3 0 0 1-1.3-1.3V6.8A1.3 1.3 0 0 1 3 5.5h10a1.3 1.3 0 0 1 1.3 1.3v3.4a1.3 1.3 0 0 1-1.3 1.3h-1.5") + r(4.5, 9, 7, 5.2, 0.7) + dot(12, 7.4, 0.6),
    Read: p("M8 4.2C6.5 3 4.3 2.8 1.8 3v9.6c2.5-.2 4.7 0 6.2 1.2 1.5-1.2 3.7-1.4 6.2-1.2V3C11.7 2.8 9.5 3 8 4.2zM8 4.2v9.6"),
    ReloadToolbar: p("M13.3 8a5.3 5.3 0 1 1-1.7-3.9M13.4 1.8v3.1h-3.1"),
    Resources: r(4.5, 1.5, 9, 10, 1.5) + p("M2.5 4.5V12A2.5 2.5 0 0 0 5 14.5h6M7 5h4M7 8h4"),
    Rulers: r(1.5, 5, 13, 6, 1) + p("M4.5 5v2.5M7 5v3.5M9.5 5v2.5M12 5v3.5"),
    Search: GLASS,
    Sources: p("M9.3 1.5H4.5A1.5 1.5 0 0 0 3 3v10a1.5 1.5 0 0 0 1.5 1.5h7A1.5 1.5 0 0 0 13 13V5.2zM9.3 1.5v3.7H13M6.8 7.8 5.2 9.6l1.6 1.8M9.2 7.8l1.6 1.8-1.6 1.8"),
    SourcesPaused: p("M9.3 1.5H4.5A1.5 1.5 0 0 0 3 3v10a1.5 1.5 0 0 0 1.5 1.5h7A1.5 1.5 0 0 0 13 13V5.2zM9.3 1.5v3.7H13") + p("M6.7 8v4M9.3 8v4", ' stroke-width="1.6"'),
    SplitToggleUp: PANEL + p("M1.5 8h13M6.2 12.2 8 10.5l1.8 1.7"),
    Storage: COIN + p("M2.5 8c0 1.2 2.5 2.1 5.5 2.1s5.5-.9 5.5-2.1"),
    Stroke: p("M2 13C3.5 5 7 4 8 8s4 3 6-5", ' stroke-width="1.8"'),
    Time: c(8, 8, 6) + p("M8 4.3V8l2.5 1.6"),
    Timeline: c(8, 9, 5.3) + p("M8 9V6M6.3 1.5h3.4M8 1.5v2.2M12 4.7l.9-.9"),
    ToggleBottomSidebar: PANEL + p("M1.5 9.5h13"), ToggleLeftSidebar: PANEL + p("M6 2.5v11"), ToggleRightSidebar: PANEL + p("M10 2.5v11"),
    Undock: p("M4.5 11H3a1.5 1.5 0 0 1-1.5-1.5V4A1.5 1.5 0 0 1 3 2.5h6.5A1.5 1.5 0 0 1 11 4v1") + r(5.5, 6, 9, 7.5, 1.5) + p("M5.5 8.3h9"),
    Viewport: p("M2 5.5V3.2A1.2 1.2 0 0 1 3.2 2h2.3M10.5 2h2.3A1.2 1.2 0 0 1 14 3.2v2.3M14 10.5v2.3a1.2 1.2 0 0 1-1.2 1.2h-2.3M5.5 14H3.2A1.2 1.2 0 0 1 2 12.8v-2.3"),
    Weight: p("M4.3 5.5h7.4l1.8 8h-11z") + c(8, 3.6, 1.9),
    Write: p("M9.6 3.3 12.2 5.9 6 12l-3.2.6.6-3.2zM8.5 14h5.5"),
    ZoomIn: GLASS + p("M6.8 4.8v4M4.8 6.8h4"), ZoomOut: GLASS + p("M4.8 6.8h4"),
});

// How boxes and rows are set in what holds them. The interface turns them for columns.
const TOP = "M1 1.5h14", BOTTOM = "M1 14.5h14", rows = (...at) => at.map(([y, h]) => block(3, y, 10, h, 0.6)).join("");
lines("0 0 16 16", {
    AlignContentStart: p(TOP) + rows([3.5, 2.5], [7.5, 2.5]), AlignContentEnd: p(BOTTOM) + rows([6, 2.5], [10, 2.5]), AlignContentCenter: rows([4.3, 2.5], [9.2, 2.5]) + p("M1 8h14", ' stroke-dasharray="1.6 1.6"'),
    AlignContentSpaceBetween: p(TOP + BOTTOM) + rows([3, 2.5], [10.5, 2.5]), AlignContentSpaceAround: p(TOP + BOTTOM) + rows([4, 2.3], [9.7, 2.3]), AlignContentSpaceEvenly: p(TOP + BOTTOM) + rows([4.9, 2.1], [9, 2.1]), AlignContentStretch: p(TOP + BOTTOM) + rows([3, 4.5], [8.5, 4.5]),
    AlignItemsStart: p(TOP) + block(3.5, 3.3, 3.5, 9, 0.6) + block(9, 3.3, 3.5, 5.5, 0.6), AlignItemsEnd: p(BOTTOM) + block(3.5, 3.7, 3.5, 9, 0.6) + block(9, 7.2, 3.5, 5.5, 0.6),
    AlignItemsCenter: p("M1 8h14") + block(3.5, 3, 3.5, 10, 0.6) + block(9, 5, 3.5, 6, 0.6), AlignItemsStretch: p(TOP + BOTTOM) + block(3.5, 3.3, 3.5, 9.4, 0.6) + block(9, 3.3, 3.5, 9.4, 0.6),
    AlignmentUnknown: p("M5.7 5.8a2.3 2.3 0 1 1 3.6 1.9C8.3 8.4 8 9 8 9.9") + dot(8, 12.2),
});

lines("0 0 15 15", {
    Export: p("M7.5 9.5V1.7M4.7 4.3l2.8-2.6 2.8 2.6M4.5 6.5h-1A1.5 1.5 0 0 0 2 8v4a1.5 1.5 0 0 0 1.5 1.5h8A1.5 1.5 0 0 0 13 12V8a1.5 1.5 0 0 0-1.5-1.5h-1"),
    Import: p("M7.5 1.7v7.8M4.7 6.9l2.8 2.6 2.8-2.6M4.5 5.5h-1A1.5 1.5 0 0 0 2 7v5a1.5 1.5 0 0 0 1.5 1.5h8A1.5 1.5 0 0 0 13 12V7a1.5 1.5 0 0 0-1.5-1.5h-1"),
    Filter: p("M2 4.5h11M4 7.5h7M6 10.5h3"),
    Gear: c(7.5, 7.5, 2) + p("M6.4 1.8h2.2l.3 1.7 1.3.7 1.6-.6 1.1 1.9-1.3 1.1v1.5l1.3 1.1-1.1 1.9-1.6-.6-1.3.7-.3 1.7H6.4l-.3-1.7-1.3-.7-1.6.6-1.1-1.9 1.3-1.1V6.6L2.1 5.5l1.1-1.9 1.6.6 1.3-.7z"),
    NavigationItemTrash: p("M3.2 4.5 4 12.2A1.2 1.2 0 0 0 5.2 13.3h4.6A1.2 1.2 0 0 0 11 12.2l.8-7.7M2 4.3h11M5.6 4.2V2.9a1 1 0 0 1 1-1h1.8a1 1 0 0 1 1 1v1.3M6.3 6.7l.2 4M8.7 6.7l-.2 4"),
    Pause: p("M5 3v9M10 3v9", ' stroke-width="2.2"'),
    Plus15: p("M7.5 2.5v10M2.5 7.5h10"),
    StepInto: p("M7.5 1.5v7M4.7 5.9l2.8 2.6 2.8-2.6") + dot(7.5, 12, 1.5), StepOut: p("M7.5 9V1.8M4.7 4.4l2.8-2.6 2.8 2.6") + dot(7.5, 12, 1.5),
    StepOver: p("M2.3 8a5.3 5.3 0 0 1 10-1.3M12.7 3.5v3.3H9.4") + dot(7.5, 11.5, 1.5), StepNext: p("M1.7 7.5h7M6.2 4.8 8.8 7.5l-2.6 2.7") + dot(12, 7.5, 1.5),
});
lines("0 0 13 13", {
    LayerBorders: r(1.5, 1.5, 10, 10, 1, ' stroke-dasharray="2 1.7"') + r(4.5, 4.5, 4, 4, 0.6), Minus: p("M2.5 6.5h8"), Plus13: p("M6.5 2.5v8M2.5 6.5h8"),
    NavigationItemCheckers: r(1.5, 1.5, 10, 10, 1) + block(1.5, 1.5, 5, 5) + block(6.5, 6.5, 5, 5), NavigationItemCurleyBraces: p("M4.7 1.7q-1.5 0-1.5 1.4v1.9q0 1.5-1.5 1.5 1.5 0 1.5 1.5v1.9q0 1.4 1.5 1.4M8.3 1.7q1.5 0 1.5 1.4v1.9q0 1.5 1.5 1.5-1.5 0-1.5 1.5v1.9q0 1.4-1.5 1.4"),
    Start: f("M3.2 2.3a.7.7 0 0 1 1-.6l6.5 4.2a.7.7 0 0 1 0 1.2L4.2 11.3a.7.7 0 0 1-1-.6z"), Stop: block(2.5, 2.5, 8, 8, 1.3),
    ReloadFull: p("M11 6.5a4.5 4.5 0 1 1-1.5-3.35M11 1.3v2.8H8.2"),
});
lines("0 0 13 14", {
    NavigationItemCodeCoverage: p("M4.5 3h7M4.5 7h5M4.5 11h6") + block(1, 2, 1.5, 6, 0.7) + block(1, 10, 1.5, 2, 0.7, ' opacity="0.4"'),
    NavigationItemNetworkOverride: p("M3.5 12V3M1.3 5.2 3.5 3l2.2 2.2M9.5 2v9M7.3 8.8 9.5 11l2.2-2.2"), NavigationItemTypes: r(1, 2, 11, 10, 2) + p("M4 5h5M6.5 5v4.5"),
});
lines("0 0 12 12", {AuditStart: f("M2.7 1.9a.7.7 0 0 1 1.1-.6l6 4.1a.7.7 0 0 1 0 1.2l-6 4.1a.7.7 0 0 1-1.1-.6z"), AuditStop: block(2, 2, 8, 8, 1.3)});
lines("0 0 16 14", {Close: p("m5 4 6 6M11 4l-6 6"), CloseWhite: p("m5 4 6 6M11 4l-6 6", ' stroke="white"')});
lines("0 0 16 13", {CallStack: r(2, 1.5, 12, 3, 1) + r(2, 8.5, 12, 3, 1) + p("M4 6.5h8")});
lines("0 0 16 11", {Show: EYE + c(8, 5.5, 2.3), "Hide-currentColor": EYE + c(8, 5.5, 2.3) + p("M3 10.3 13 .7"), "Hide-white": g(EYE + c(8, 5.5, 2.3) + p("M3 10.3 13 .7"), 'stroke="white"'), "Hide-black": g(EYE + c(8, 5.5, 2.3) + p("M3 10.3 13 .7"), 'stroke="black"')});
lines("0 0 13 16", {Overflow: p("m2 4 4 4-4 4M7 4l4 4-4 4")});
lines("0 0 5 12", {UpDownArrows: p("M.7 4.3 2.5 2.2l1.8 2.1M.7 7.7l1.8 2.1 1.8-2.1")});
lines("0 0 7 16", {HierarchicalNavigationItemChevron: p("m2 4.5 3 3.5-3 3.5", ' stroke="rgb(108, 108, 108)"')});
const LEFT = "M7 3.5 2.5 8 7 12.5", RIGHT = "M3 3.5 7.5 8 3 12.5";
lines("0 0 10 16", Object.fromEntries([["left", LEFT], ["right", RIGHT]].flatMap(([side, d]) => [["mask", "currentColor"], ["normal", "hsl(0, 0%, 33%)"], ["active", "hsl(0, 0%, 16.5%)"]].map(([state, colour]) => [`BackForwardArrows-${side}-arrow-${state}`, p(d, ` stroke="${colour}" stroke-width="1.4"`)]))));

// ----- What the page's own style colours -----
const TAG = "M1.5 1.5H15a1.5 1.5 0 0 1 1 .4L20.5 6 16 10.1a1.5 1.5 0 0 1-1 .4H1.5a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1z";
plain("0 0 23 12", {Breakpoint: p(TAG)});
plain("0 0 15 15", {Breakpoints: p("M2.3 4h6.2a1.2 1.2 0 0 1 .9.4l2.9 3.1-2.9 3.1a1.2 1.2 0 0 1-.9.4H2.3a.8.8 0 0 1-.8-.8V4.8a.8.8 0 0 1 .8-.8z"), Resume: p("M5.5 3.3a.8.8 0 0 1 1.2-.7l6.3 4.2a.8.8 0 0 1 0 1.4l-6.3 4.2a.8.8 0 0 1-1.2-.7z") + r(1.5, 2.5, 2.5, 10, 0.5)});
plain("0 0 15 13", {DOMBreakpoint: p("M1.5 3h7.3a1 1 0 0 1 .7.3L12.8 6.5 9.5 9.7a1 1 0 0 1-.7.3H1.5a.8.8 0 0 1-.8-.8V3.8a.8.8 0 0 1 .8-.8z")});
plain("0 0 16 16", {
    ActiveCallFrame: p("M3 5.5h5V3.2a.5.5 0 0 1 .8-.4l5.4 4.8a.5.5 0 0 1 0 .8l-5.4 4.8a.5.5 0 0 1-.8-.4V10.5H3a.8.8 0 0 1-.8-.8V6.3A.8.8 0 0 1 3 5.5z"),
    BoxShadow: r(5, 5, 10, 10, 1.5, ' opacity="0.35"') + r(1.5, 1.5, 10, 10, 1.5, ' fill="white" stroke="black"'),
    Composite: r(1.5, 1.5, 9, 9, 1, ' opacity="0.4"') + r(5.5, 5.5, 9, 9, 1), Dominator: c(8, 3.2, 2, ' fill="none" stroke="black"') + p("M8 5.2v2.3M3 12V9.5h10V12M8 7.5V12", ' fill="none" stroke="black"') + [3, 8, 13].map((x) => c(x, 13.2, 1.2)).join(""),
    Fill: p("M2.2 9.3 8 3.5l5.4 5.4-4.6 4.6a1.5 1.5 0 0 1-2.1 0z") + p("M6.2 1.7 8.7 4.2", ' stroke="black" stroke-linecap="round"') + p("M14.2 11.3q1.3 1.9 0 2.7-1.5-.8 0-2.7z"),
    LineStyle: r(2, 2.5, 12, 1) + r(2, 6, 12, 2) + r(2, 10.5, 12, 3.2), Palette: p("M8 1.8a6.2 6.2 0 1 0 0 12.4c1.2 0 1.5-.8 1.1-1.6-.5-1.1.1-2.1 1.3-2.1h1.7a2.1 2.1 0 0 0 2.1-2.2C14 4.6 11.4 1.8 8 1.8zM4.6 9a1 1 0 1 1 0-2 1 1 0 0 1 0 2zm1.7-3.3a1 1 0 1 1 0-2 1 1 0 0 1 0 2zm3.6 0a1 1 0 1 1 0-2 1 1 0 0 1 0 2z", ' fill-rule="evenodd"'),
    Shadow: r(5, 5, 9.5, 9.5, 1, ' opacity="0.35"') + r(1.5, 1.5, 9.5, 9.5, 1), Text: p("M3 2.5h10v2.7h-1.2l-.4-1.3H8.9v8.4l1.5.4v.8H5.6v-.8l1.5-.4V3.9H4.6l-.4 1.3H3z"), Transform: p("M8 1l2.5 3H8.7v3.3H12V5.5L15 8l-3 2.5V8.7H8.7V12h1.8L8 15l-2.5-3h1.8V8.7H4v1.8L1 8l3-2.5v1.8h3.3V4H5.5z"),
});
plain("0 0 10 10", {UserInputPrompt: p("M2.7 1.6 6.3 5 2.7 8.4l1 1.1L8.5 5 3.7.5z"), UserInputPromptPrevious: p("M2.7 1.6 6.3 5 2.7 8.4l1 1.1L8.5 5 3.7.5z", ' fill="rgb(136, 136, 136)"'), UserInputResult: p("M7.3 1.6 3.7 5l3.6 3.4-1 1.1L1.5 5 6.3.5z", ' fill="rgb(181, 181, 181)"')});

// ----- Marks with a colour of their own -----
const disc = (fill, inside) => c(5, 5, 4.5, ` fill="${fill}"`) + g(inside, 'fill="none" stroke="white" stroke-width="1.2" stroke-linecap="round"'), BANG = p("M5 2.7v2.7") + c(5, 7.3, 0.15);
const alarm = (fill) => p("M4.4 1a.7.7 0 0 1 1.2 0l4 7.3a.7.7 0 0 1-.6 1H1a.7.7 0 0 1-.6-1z", ` fill="${fill}"`) + g(p("M5 3.7v2.2") + c(5, 7.6, 0.1), 'stroke="white" stroke-width="1.1" stroke-linecap="round"');
plain("0 0 10 10", {
    Error: disc("rgb(231, 38, 34)", BANG), Warning: alarm("rgb(246, 187, 14)"), Info: disc("rgb(11, 90, 251)", p("M5 4.7v2.7") + c(5, 2.7, 0.15)), Debug: disc("rgb(123, 178, 238)", p("M3.5 5h3")), Log: c(5, 5, 2.5, ' fill="rgb(181, 181, 181)"'),
    ...Object.fromEntries([["normal", "hsla(0, 0%, 0%, 0.5)"], ["active", "hsla(0, 0%, 0%, 0.7)"]].map(([state, fill]) => [`InfoIcon-${state}`, disc(fill, p("M5 4.7v2.7") + c(5, 2.7, 0.15))])),
    ...Object.fromEntries([["normal", "hsla(0, 0%, 0%, 0.5)"], ["active", "hsla(0, 0%, 0%, 0.7)"], ["selected", "white"], ["selected-active", "hsla(0, 0%, 100%, 0.75)"]].map(([state, fill]) => [`GoToArrow-${state}`, p("M5 .5a4.5 4.5 0 1 0 0 9 4.5 4.5 0 0 0 0-9zm.2 1.9L7.8 5 5.2 7.6l-.8-.8L5.6 5.6H2.3V4.4h3.3L4.4 3.2z", ` fill="${fill}" fill-rule="evenodd"`)])),
});
const mark = (fill, edge, inside) => c(8, 8, 6.5, ` fill="${fill}" stroke="${edge}"`) + g(inside, 'fill="none" stroke="white" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"');
const RED = ["rgb(216, 82, 92)", "rgb(219, 25, 34)"], GREY = ["rgb(202, 202, 202)", "rgb(153, 153, 153)"];
plain("0 0 16 16", {
    AuditTestError: mark(...RED, p("M8 4.7v4") + c(8, 11.3, 0.2)), AuditTestFail: mark(...RED, p("m5.7 5.7 4.6 4.6M10.3 5.7l-4.6 4.6")), AuditTestNoResult: mark(...GREY, p("M6.2 6.3a1.9 1.9 0 1 1 2.9 1.5Q8 8.5 8 9.3") + c(8, 11.5, 0.2)),
    AuditTestPass: mark("rgb(181, 201, 116)", "rgb(148, 172, 85)", p("m5 8.3 2 2 4-4.5")), AuditTestUnsupported: mark(...GREY, p("M5.5 8h5")), AuditTestWarn: mark("rgb(243, 222, 156)", "rgb(201, 181, 118)", p("M8 4.7v4") + c(8, 11.3, 0.2)),
    ErrorsEnabled: p("M5.3 1.7h5.4l3.6 3.6v5.4l-3.6 3.6H5.3l-3.6-3.6V5.3z", ' fill="rgb(201, 55, 57)" stroke="rgb(201, 55, 57)" stroke-linejoin="round"') + p("M8 4.8v3.9M8 11v.1", ' stroke="white" stroke-width="1.5" stroke-linecap="round"'),
    IssuesEnabled: p("M8 2.2 14.3 13.4H1.7z", ' fill="rgb(224, 164, 4)" stroke="rgb(224, 164, 4)" stroke-linejoin="round" stroke-width="1.5"') + p("M8 6.2v3.2M8 11.6v.1", ' stroke="white" stroke-width="1.5" stroke-linecap="round"'),
    Canvas2D: r(1.5, 2.5, 13, 11, 1, ' fill="white" stroke="#4d4d4d"') + p("M4 10.5c1.5-5 3.5-5 4-2.5s2 2.5 4-2.5", ' fill="none" stroke="#666" stroke-linecap="round" stroke-width="1.3"'),
    Canvas3D: r(1.5, 2.5, 13, 11, 1, ' fill="white" stroke="#4d4d4d"') + p("m8 4.6 3 1.7v3.4l-3 1.7-3-1.7V6.3z", ' fill="#ccc" stroke="#666" stroke-linejoin="round"') + p("m5 6.3 3 1.7 3-1.7M8 8v3.4", ' fill="none" stroke="#666" stroke-linejoin="round"'),
    Image: r(1.5, 2.5, 13, 11, 1, ' fill="rgb(191, 215, 233)" stroke="grey"') + p("m2 11.5 3.5-4 2.5 2.5 2-2 4 4v1H2z", ' fill="rgb(133, 208, 163)"') + c(11, 5.7, 1.2, ' fill="rgb(245, 245, 245)"'),
    Recording: p("M3.5 1.5h6l3 3v10h-9z", ' fill="none" stroke="rgb(26, 26, 26)" stroke-linejoin="round"') + c(8, 9, 2, ' fill="rgb(26, 26, 26)"'),
});
const spot = (inside) => c(7, 7, 5.5, ' fill="rgb(191, 222, 255)" stroke="rgb(0, 122, 255)"') + g(inside, 'fill="rgb(0, 122, 255)" stroke="rgb(0, 122, 255)" stroke-linecap="round" stroke-linejoin="round"');
plain("0 0 14 14", {EventCancel: spot(p("m5.2 5.2 3.6 3.6M8.8 5.2 5.2 8.8")), EventIteration: spot(p("M9.3 7a2.3 2.3 0 1 1-.7-1.7M9.4 4v1.7H7.7", ' fill="none"')), EventPause: spot(p("M5.7 5v4M8.3 5v4", ' stroke-width="1.4"')), EventPlay: spot(p("M5.7 4.8 9.2 7 5.7 9.2z")), EventProcessing: spot([4.5, 7, 9.5].map((x) => c(x, 7, 0.4)).join("")), EventStop: spot(r(5.2, 5.2, 3.6, 3.6, 0.4))}, true);
plain("0 0 13 13", {
    FilterFieldGlyph: p("M2 4h9M3.7 6.7h5.6M5.3 9.4h2.4", ' stroke="rgb(127, 127, 127)" stroke-linecap="round" fill="none" stroke-width="1.2"'), Record: c(6.5, 6.5, 4.5, ' fill="red"'),
    ...Object.fromEntries([["normal", "hsl(0, 0%, 55%)"], ["active", "hsl(0, 0%, 50%)"], ["selected", "white"]].flatMap(([state, fill]) => [[`DisclosureTriangles-closed-${state}`, p("M4.6 3.1 9.2 6.5 4.6 9.9z", ` fill="${fill}" stroke="${fill}" stroke-linejoin="round"`)], [`DisclosureTriangles-open-${state}`, p("M3.1 4.6 6.5 9.2 9.9 4.6z", ` fill="${fill}" stroke="${fill}" stroke-linejoin="round"`)]])),
});
plain("0 0 8 10", {Locked: r(1, 4.3, 6, 5, 1, ' fill="hsla(0, 0%, 0%, 0.5)"') + p("M2.3 4.5V2.8a1.7 1.7 0 0 1 3.4 0v1.7", ' fill="none" stroke="hsla(0, 0%, 0%, 0.5)"')});
plain("0 0 9 8", {"SortIndicatorArrows-up-arrow-normal": p("M2 5 4.5 2.5 7 5", ' fill="none" stroke="hsl(0, 0%, 33%)" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round"'), "SortIndicatorArrows-down-arrow-normal": p("M2 3 4.5 5.5 7 3", ' fill="none" stroke="hsl(0, 0%, 33%)" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round"')});
plain("0 0 6 6", {Checkers: r(0, 0, 3, 3, 0, ' fill="rgb(204, 204, 204)"') + r(3, 3, 3, 3, 0, ' fill="rgb(204, 204, 204)"')}, true);
plain("0 0 50 50", {Receiving: p("M25 8v26M14 24l11 11 11-11M10 42h30", ' fill="none" stroke="hsl(0, 0%, 75%)" stroke-width="4" stroke-linecap="round" stroke-linejoin="round"'), Sending: p("M25 36V10M14 20 25 9l11 11M10 42h30", ' fill="none" stroke="hsl(0, 0%, 75%)" stroke-width="4" stroke-linecap="round" stroke-linejoin="round"')});
// Twelve drawings of one wheel, each a step further on.
for (let step = 0; step < 12; ++step)
    plain("0 0 32 32", {[`IndeterminateProgressSpinner${step + 1}`]: g([...Array(12).keys()].map((i) => p("M16 9V3.5", ` transform="rotate(${(step - i) * 30} 16 16)" opacity="${Math.max(0.15, 1 - i * 0.12).toFixed(2)}"`)).join(""), 'stroke="rgb(48, 48, 48)" stroke-width="2.6" stroke-linecap="round"')});

// ----- Those that are light or dark -----
const both = (box, name, draw, end = "") => { for (const dark of [false, true]) icons.set(`${name}-${dark ? "dark" : "light"}${end}`, svg(box, draw(dark ? "white" : "black", dark ? "black" : "white", dark))); };
const ink = (colour, wide = 1) => ` fill="none" stroke="${colour}" stroke-width="${wide}" stroke-linecap="round" stroke-linejoin="round"`;
both("0 0 16 16", "Beacon", (a) => c(8, 8, 1.6, ` fill="${a}"`) + p("M5 11a4.2 4.2 0 0 1 0-6M11 5a4.2 4.2 0 0 1 0 6M2.9 13.1a7.2 7.2 0 0 1 0-10.2M13.1 2.9a7.2 7.2 0 0 1 0 10.2", ink(a) + ' opacity="0.7"'));
both("0 0 16 16", "SkipNetwork", (a) => c(8, 8, 6.5, ink(a)) + p("m3.5 12.5 9-9M4 6.5q4-3 8 0M5.8 9.3q2.2-1.7 4.4 0", ink(a)));
both("0 0 16 16", "Stopwatch", (a, b, dark) => c(8, 9, 5.5, ` fill="${dark ? "hsl(0, 0%, 13%)" : "hsl(240, 26%, 96%)"}" stroke="hsl(240, 2%, 57%)"`) + p("M6.5 1.5h3M8 1.5v2", ink("hsl(240, 2%, 57%)", 1.3)) + p("M8 9 10.5 6.5", ink("hsl(360, 54%, 62%)", 1.3)));
both("0 0 32 32", "FolderGeneric", (a) => p("M2.5 25V7.5a2 2 0 0 1 2-2h7l3 3h13a2 2 0 0 1 2 2V25a2 2 0 0 1-2 2h-23a2 2 0 0 1-2-2z", ` fill="${a}" fill-opacity="0.18" stroke="${a}" stroke-linejoin="round"`) + p("M2.5 13h27", ` stroke="${a}"`));
const GLOBE = (a) => c(16, 16, 13.5, ink(a)) + `<ellipse cx="16" cy="16" rx="6" ry="13.5"${ink(a)}/>` + p("M2.5 16h27M4.5 9.5h23M4.5 22.5h23", ink(a));
both("0 0 32 32", "Origin", GLOBE); icons.set("Origin", svg("0 0 32 32", GLOBE("currentColor")));
const DRIVE = (a) => p("M3.3 7.6 4.8 3.2a1 1 0 0 1 .9-.7h3.6a1 1 0 0 1 .9.7l1.5 4.4", ink(a)) + r(1.5, 7.5, 12, 4.5, 1.8, ink(a)) + [8.5, 10, 11.5].map((x) => p(`M${x} 9.5v.5`, ink(a))).join("");
both("0 0 15 15", "Disk", DRIVE); icons.set("Disk", svg("0 0 15 15", DRIVE("currentColor")));
both("0 0 32 32", "Database", (a) => p("M5 7.5v17c0 2.2 4.9 4 11 4s11-1.8 11-4v-17", ` fill="${a}" fill-opacity="0.2" stroke="${a}"`) + `<ellipse cx="16" cy="7.5" rx="11" ry="4" fill="${a}" fill-opacity="0.12" stroke="${a}"/>` + p("M5 13.2c0 2.2 4.9 4 11 4s11-1.8 11-4M5 18.9c0 2.2 4.9 4 11 4s11-1.8 11-4", ink(a)));
for (const [name, light, dark] of [["database", "hsl(43, 33%, 37%)", "hsl(43, 33%, 53%)"], ["local", "hsl(222, 22%, 51%)", "hsl(222, 22%, 61%)"], ["session", "hsl(336, 19%, 53%)", "hsl(336, 19%, 60%)"]])
    both("0 0 32 32", `TableIcons-${name}`, (a, b, night) => { const line = night ? dark : light; return r(2.5, 4.5, 27, 23, 2, ` fill="${b}" fill-opacity="0.5" stroke="${line}"`) + p("M2.5 6.5a2 2 0 0 1 2-2h23a2 2 0 0 1 2 2V11h-27z", ` fill="${line}"`) + p("M2.5 16.5h27M2.5 22h27M12 11v16.5", ` stroke="${line}" fill="none"`); });
icons.set("Cookie", svg("0 0 32 32", p("M17 3a13 13 0 1 0 12 13.5 4.5 4.5 0 0 1-5.5-4.3A5.3 5.3 0 0 1 17 3z", ' fill="hsl(40, 55%, 66%)" stroke="hsl(36, 45%, 42%)" stroke-linejoin="round"') + [[11, 12, 1.9], [9.5, 20, 1.6], [17, 17.5, 2], [16.5, 25, 1.5], [23, 21.5, 1.7]].map(([x, y, w]) => c(x, y, w, ' fill="hsl(25, 45%, 30%)"')).join("")));

// Papers: a sheet with its corner turned, and on it what kind it is.
const SHEET = "M6 2.5h13.5l7 7V28a1.5 1.5 0 0 1-1.5 1.5H7A1.5 1.5 0 0 1 5.5 28V4A1.5 1.5 0 0 1 7 2.5z", TURN = "M19.5 2.5V8A1.5 1.5 0 0 0 21 9.5h5.5z";
const sheet = (edge, paper, corner) => p(SHEET, ` fill="${paper}" stroke="${edge}" stroke-linejoin="round"`) + p(TURN, ` fill="${corner}" stroke="${edge}" stroke-linejoin="round"`);
const bold = (a) => ink(a, 2), ON = {
    generic: () => "", css: (a) => p("M13.5 13q-2.5 0-2.5 2.3v2q0 2-2 2 2 0 2 2v2q0 2.2 2.5 2.2M18.5 13q2.5 0 2.5 2.3v2q0 2 2 2-2 0-2 2v2q0 2.2-2.5 2.2", bold(a)),
    font: (a) => p("m10 25 6-12.5L22 25M12.2 20.8h7.6", bold(a)), image: (a, b) => r(9.5, 13.5, 8, 8, 1, ` fill="${a}"`) + c(19.5, 21, 4.3, ` fill="${b}"`), gl: (a) => p("m16 12.5 6 3.3v6.4l-6 3.3-6-3.3v-6.4zM10 15.8l6 3.3 6-3.3M16 19.1v6.4", ink(a, 1.6)),
    js: (a) => p("M12.5 13v8.3q0 2.7-2.7 2.5M21.8 14.8q-1-1.8-3.1-1.8-2.5.1-2.5 2.5 0 2.2 2.9 2.9 3 .7 3 3-.1 2.6-3 2.6-2.5 0-3.3-2", bold(a)), markup: (a) => p("m13 14-5 5 5 5M19 14l5 5-5 5", bold(a)),
    worker: (a) => c(16, 19, 2.2, bold(a)) + [0, 60, 120, 180, 240, 300].map((turn) => p("M16 14.7v-2.2", ` transform="rotate(${turn} 16 19)"` + bold(a))).join("") + c(16, 19, 4.3, bold(a)), websocket: (a) => p("M9 16.5h13M18.5 13l3.5 3.5M23 21.5H10M13.5 25 10 21.5", bold(a)),
};
const KIND = {css: ["hsl(2, 84%, 33%)", "hsl(360, 100%, 70%)", 2], font: ["hsl(212, 43%, 28%)", "hsl(212, 73%, 63%)", 212], gl: ["hsl(208, 48%, 35%)", "hsl(208, 65%, 57%)", 208], js: ["hsl(265, 61%, 51%)", "hsl(255, 100%, 80%)", 265], worker: ["hsl(265, 61%, 51%)", "hsl(255, 100%, 80%)", 265], markup: ["hsl(226, 77%, 44%)", "hsl(226, 100%, 70%)", 226], image: ["hsl(141, 28%, 42%)", "hsl(141, 28%, 50%)", 141], websocket: ["hsl(265, 61%, 51%)", "hsl(255, 100%, 80%)", 265], generic: ["black", "white", 226]};
for (const [kind, [light, dark, hue]] of Object.entries(KIND)) {
    both("0 0 32 32", `DocumentIcons-${kind}`, (a, b, night) => sheet(a, night ? "hsl(0, 0%, 18%)" : "hsl(0, 0%, 90%)", b) + ON[kind](night ? dark : light, night ? "hsl(205, 91%, 47%)" : "hsl(205, 35%, 33%)"));
    // Replaced on this computer: the colours the other way round.
    both("0 0 32 32", `DocumentIcons-${kind}`, (a, b, night) => sheet(`hsl(${hue}, ${night ? "40%, 20%" : "60%, 75%"})`, kind === "generic" ? (night ? "hsl(0, 0%, 90%)" : "hsl(0, 0%, 18%)") : night ? dark : light, b) + ON[kind](b, night ? "hsla(0, 0%, 0%, 0.7)" : "hsla(0, 0%, 100%, 0.7)"), "-override");
}
// A piece of a file, torn above and below.
const PIECE = "M4.5 9l4-2.5 4 2.5 4-2.5 4 2.5 4-2.5 3 2v14l-3 2-4-2.5-4 2.5-4-2.5-4 2.5-4-2.5z";
const CLIPPED = {generic: () => "", css: (a) => g(ON.css(a), 'transform="translate(0 -3)"'), js: (a) => g(ON.js(a), 'transform="translate(0 -3)"'), range: (a) => p("M9 13h14M9 16.5h14M9 20h9", ink(a, 1.6))};
for (const kind of Object.keys(CLIPPED))
    both("0 0 32 32", `ClippingIcons-${kind}`, (a, b, night) => p(PIECE, ` fill="hsl(0, 0%, ${night ? 31 : 87}%)" stroke="${a}" stroke-linejoin="round"`) + CLIPPED[kind](KIND[kind]?.[night ? 1 : 0] || a));

// ----- Badges: a letter in a box, of the colour of what it is -----
const LETTER = {
    A: p("M5.2 11.5 8 4.5l2.8 7M6.2 9.3h3.6"), t: p("M7.7 4.5v5.4q0 1.7 1.8 1.5M5.9 6.7h3.4"), T: p("M5 4.7h6M8 4.7v6.8"), R: p("M5.7 11.5v-7h2.7a2 2 0 0 1 0 4.1H5.7M8.2 8.6l2.4 2.9"), S: p("M10.5 5.8Q9.8 4.5 8 4.5q-2.3.1-2.3 1.8Q5.7 7.7 8 8q2.4.5 2.4 2-.1 1.5-2.4 1.5-2 0-2.7-1.4"),
    C: p("M10.8 6.2a3.3 3.5 0 1 0 0 3.6"), D: p("M5.5 4.5v7h1.7a3.5 3.5 0 0 0 0-7z"), E: p("M10.3 4.5H5.8v7h4.5M5.8 8h3.8"), N: p("M5.4 11.5v-7l5.2 7v-7"), I: p("M8 4.5v7M6.5 4.5h3M6.5 11.5h3"), Ex: p("M8 4.3v4.5M8 11.4v.1"), f: p("M10.2 4.8Q8.1 4 8 6.2v5.3M6.2 7.4h3.5"),
    O: `<ellipse cx="8" cy="8" rx="3.3" ry="3.6"/>`, braces: p("M7 4.3q-1.5 0-1.5 1.3v1.1Q5.5 8 4.3 8q1.2 0 1.2 1.3v1.1q0 1.3 1.5 1.3M9 4.3q1.5 0 1.5 1.3v1.1Q10.5 8 11.7 8q-1.2 0-1.2 1.3v1.1q0 1.3-1.5 1.3"), M: p("M4.7 11.5v-7L8 9l3.3-4.5v7"), P: p("M5.9 11.5v-7h2.4a2.1 2.1 0 0 1 0 4.2H5.9"), F: p("M10.3 4.5H6v7M6 8h3.6"),
    question: p("M5.9 6.2a2.1 2 0 1 1 3.2 1.7Q8 8.5 8 9.4M8 11.6v.1"), L: p("M6 4.5v7h4.3"), B: p("M5.7 4.5h2.4a1.7 1.7 0 0 1 0 3.4H5.7zM5.7 7.9h2.7a1.8 1.8 0 0 1 0 3.6H5.7z"), arrows: p("M4.5 6.3h6.7M9.4 4.5l1.9 1.8-1.9 1.8M11.5 9.7H4.8M6.6 7.9 4.7 9.7l1.9 1.8"), down: p("M8 4.5v6.8M5.2 8.7 8 11.5l2.8-2.8"),
    list: p("M4.7 5.3h6.6M4.7 8h6.6M4.7 10.7h6.6"), line: p("M4.7 5.3h6.6M4.7 10.7h6.6", ' opacity="0.55"') + p("M4.7 8h6.6", ' stroke-width="1.9"'), tree: p("M4.7 5h4M7 8h4.3M7 11h4.3M5.5 5v6H7M5.5 8H7"),
};
const HUE = {grey: ["hsl(0, 0%, 85%)", "hsl(0, 0%, 60%)", "hsl(0, 0%, 20%)", "hsl(0, 0%, 79%)"], blue: ["hsl(210, 50%, 72%)", "hsl(212, 27%, 54%)", "hsl(210, 50%, 21%)", "hsl(212, 94%, 54%)"], red: ["hsl(359, 69%, 76%)", "hsl(359, 39%, 59%)", "hsl(359, 69%, 25%)", "hsl(357, 50%, 50%)"], green: ["hsl(118, 26%, 72%)", "hsl(117, 15%, 53%)", "hsl(118, 26%, 24%)", "hsl(117, 56%, 65%)"], purple: ["hsl(281, 26%, 72%)", "hsl(279, 15%, 53%)", "hsl(281, 26%, 23%)", "hsl(279, 40%, 53%)"], beige: ["hsl(28, 51%, 78%)", "hsl(28, 28%, 62%)", "hsl(28, 51%, 21%)", "hsl(28, 56%, 65%)"], yellow: ["hsl(46, 85%, 77%)", "hsl(46, 48%, 61%)", "hsl(46, 85%, 25%)", "hsl(46, 86%, 61%)"], lime: ["hsl(77, 49%, 61%)", "hsl(79, 45%, 43%)", "hsl(77, 49%, 23%)", "hsl(79, 75%, 52%)"], cyan: ["hsl(192, 50%, 75%)", "hsl(192, 48%, 45%)", "hsl(192, 50%, 20%)", "hsl(192, 48%, 52%)"], teal: ["hsl(172, 48%, 75%)", "hsl(173, 46%, 45%)", "hsl(173, 48%, 20%)", "hsl(173, 50%, 52%)"]};
const badge = (fill, edge, letter, words) => r(1.5, 1.5, 13, 13, 2.5, ` fill="${fill}" stroke="${edge}"`) + g(LETTER[letter], `fill="none" stroke="${words}" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"`);
const BADGES = `Assertion A blue|AuditTestCase t blue|AuditTestCaseResult t grey|AuditTestGroup T blue|AuditTestGroupResult T grey|CallTrees tree grey|DebuggerStatement D blue|DOMBreakpointAttributeModified A blue|DOMBreakpointNodeRemoved R blue|DOMBreakpointSubtreeModified S blue|DOMCharacterData C red|DOMComment C green|DOMDocument D grey|DOMDocumentType D grey|DOMElement E purple|DOMNode N grey|DOMTextNode T red|Events list grey|EventBreakpointAnimationFrame R blue|EventBreakpointInterval I blue|EventBreakpointListener E blue|EventBreakpointTimeout T blue|EventListener E beige|Exception Ex blue|Function f green|HeapSnapshot S grey|HeapSnapshotDiff D green|HeapSnapshotInstances O yellow|HeapSnapshotList list grey|HeapSnapshotObjectGraph braces red|HeapSnapshotSummary S grey|Microtask M blue|Native N grey|Object O yellow|PausedBreakpoint P red|PerformanceEntry P teal|Program S purple|PseudoElement P red|Reflection R blue|RenderingFrame F grey|Request question beige|Response down blue|ResultLine line grey|Source list grey|StyleRuleAuthor braces blue|StyleRuleUser braces yellow|StyleRuleUserAgent braces red|StyleRuleInspector braces green|StyleRuleInherited braces grey|StyleRuleInheritedElement E grey|StyleRulePseudoAuthor P blue|StyleRulePseudoUser P yellow|StyleRulePseudoUserAgent P red|StyleRulePseudoInspector P green|SymbolicBreakpoint f blue|TailDeletedFunction f grey|TimelineRecordAnimationFrame A purple|TimelineRecordAPI S grey|TimelineRecordComposite C lime|TimelineRecordConsoleProfile P purple|TimelineRecordCSSAnimation A green|TimelineRecordCSSTransition T green|TimelineRecordEvent E purple|TimelineRecordGarbageCollection C grey|TimelineRecordLayout L red|TimelineRecordMediaElement E green|TimelineRecordPaint P lime|TimelineRecordProbeSampled P purple|TimelineRecordScriptEvaluated S purple|TimelineRecordStyle S beige|TimelineRecordTimer T purple|TypeBigInt B cyan|TypeBoolean B purple|TypeNull N grey|TypeNumber N blue|TypeObject O yellow|TypeRegex R red|TypeString S red|TypeSymbol S teal|TypeUndefined question grey|URLBreakpoint arrows blue`;
for (const [name, letter, hue] of BADGES.split("|").map((one) => one.split(" ")))
    both("0 0 16 16", `TypeIcons-${name}`, (a, b, dark) => { const [fill, edge, deep, shine] = HUE[hue]; return dark ? badge(deep, shine, letter, hue === "grey" ? "white" : shine) : badge(fill, edge, letter, hue === "grey" ? "hsl(0, 0%, 40%)" : "white"); });
icons.set("TypeIcons-HeapSnapshot-selected", svg("0 0 16 16", badge("hsl(212, 92%, 54%)", "hsl(212, 92%, 54%)", "S", "white")));

// What a timeline is of: a drawing in a disc.
const TOOL = {
    Network: ["blue", p("M5.8 11V5.3M4 7l1.8-1.7L7.6 7M10.2 5v5.7M8.4 9l1.8 1.7L12 9")], CPU: ["green", r(5.5, 5.5, 5, 5, 0.8) + p("M6.7 5.5V3.8M9.3 5.5V3.8M6.7 12.2v-1.7M9.3 12.2v-1.7M5.5 6.7H3.8M5.5 9.3H3.8M12.2 6.7h-1.7M12.2 9.3h-1.7")], HeapAllocations: ["brown", p("m8 4.2 3.3 1.9v3.8L8 11.8 4.7 9.9V6.1zM4.7 6.1 8 8l3.3-1.9M8 8v3.8")],
    Layout: ["lime", p("M11 4.7 7.7 8M7.7 8a1.3 1.3 0 0 0-1.9.2c-.7.7-.3 1.8-1.5 2.6 1.5.6 2.8.3 3.5-.4A1.5 1.5 0 0 0 7.7 8z")], Media: ["teal", p("M6.5 5v6l4.5-3z", ' fill="white"')], Memory: ["brown", p("M5 11V8.5M8 11V5M11 11V7", ' stroke-width="1.8"')], RenderingFrames: ["red", p("M5 11V7M8 11V5M11 11V8.5", ' stroke-width="1.8"')],
    Screenshots: ["pink", r(4.3, 5.8, 7.4, 5.2, 1) + p("M6.5 5.7 7 4.8h2l.5.9") + c(8, 8.4, 1.2)], Scripts: ["purple", p("M6.3 5.3 4 8l2.3 2.7M9.7 5.3 12 8l-2.3 2.7")], Thread: ["blue", p("M5.2 5q3 1.5 0 3t0 3M8 5q3 1.5 0 3t0 3M10.8 5q3 1.5 0 3t0 3", ' transform="translate(-.8 0)"')],
};
const DISC = {blue: ["hsl(207, 64%, 67%)", "hsl(202, 55%, 51%)", "hsl(210, 50%, 21%)", "hsl(212, 94%, 54%)"], red: ["hsl(360, 64%, 75%)", "hsl(360, 54%, 62%)", "hsl(359, 69%, 25%)", "hsl(357, 77%, 59%)"], green: ["hsl(118, 43%, 55%)", "hsl(118, 33%, 42%)", "hsl(118, 26%, 24%)", "hsl(117, 56%, 65%)"], purple: ["hsl(269, 65%, 74%)", "hsl(273, 33%, 58%)", "hsl(269, 26%, 23%)", "hsl(273, 40%, 53%)"], brown: ["hsl(22, 59%, 70%)", "hsl(22, 40%, 50%)", "hsl(28, 51%, 21%)", "hsl(28, 56%, 65%)"], lime: ["hsl(76, 49%, 60%)", "hsl(79, 43%, 48%)", "hsl(77, 49%, 23%)", "hsl(79, 75%, 52%)"], teal: ["hsl(143, 24%, 66%)", "hsl(153, 24%, 51%)", "hsl(143, 48%, 20%)", "hsl(153, 50%, 52%)"]};
DISC.pink = DISC.red;
for (const [name, [hue, inside]] of Object.entries(TOOL))
    both("0 0 16 16", `IdentifierIcons-${name}${name === "Thread" ? "" : "Instrument"}`, (a, b, dark) => { const [fill, edge, deep, shine] = DISC[hue]; return c(8, 8, 7, ` fill="${dark ? deep : fill}" stroke="${dark ? shine : edge}"`) + g(inside, 'fill="none" stroke="white" stroke-linecap="round" stroke-linejoin="round"'); });

// ----- What WebKit has as pictures -----
const knob = (fill) => p("M2 2.5A1.5 1.5 0 0 1 3.5 1h6A1.5 1.5 0 0 1 11 2.5v7.7a1.5 1.5 0 0 1-.4 1L7.1 15a.8.8 0 0 1-1.2 0L2.4 11.2a1.5 1.5 0 0 1-.4-1z", ` fill="${fill}" stroke="hsla(0, 0%, 0%, 0.35)"`);
plain("0 0 13 17", {SliderThumb: knob("white"), SliderThumbPressed: knob("hsl(0, 0%, 88%)")}, true);
const stop = (edge) => p("M10 1 5.5 6v16A1.5 1.5 0 0 0 7 23.5h6a1.5 1.5 0 0 0 1.5-1.5V6z", ` fill="white" stroke="${edge}" stroke-linejoin="round"`);
plain("0 0 20 26", {GradientStop: stop("hsla(0, 0%, 0%, 0.4)"), GradientStopSelected: stop("hsl(212, 92%, 54%)")}, true);
plain("0 0 15 13", {HoverMenuButton: r(0.5, 0.5, 14, 12, 3, ' fill="hsla(0, 0%, 60%, 0.9)"') + p("M4 6.5h.1M7.5 6.5h.1M11 6.5h.1", ' stroke="white" stroke-width="2" stroke-linecap="round"')}, true);
plain("0 0 9 13", {InstructionPointer: p("M.5 2h3.8L8.5 6.5 4.3 11H.5z", ' fill="hsl(118, 43%, 55%)" stroke="hsl(118, 33%, 42%)" stroke-linejoin="round"')}, true);
plain("0 0 15 15", {ColorIcon: c(7.5, 7.5, 6, ' fill="hsl(210, 80%, 60%)" stroke="hsla(0, 0%, 0%, 0.3)"') + p("M7.5 7.5V1.5a6 6 0 0 1 5.2 9z", ' fill="hsl(0, 80%, 62%)"') + p("M7.5 7.5l5.2 3a6 6 0 0 1-10.4 0z", ' fill="hsl(118, 45%, 52%)"')}, true);

// ----- What a Mac draws in its controls -----
const white = ' fill="none" stroke="white" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"';
plain("0 0 14 14", {Ticked: p("m3.8 7.3 2.2 2.3 4.2-5.2", white), Mixed: p("M4 7h6", white), Chosen: c(7, 7, 2.6, ' fill="white"')});
both("0 0 7 11", "Choices", (a) => p("M1.2 4 3.5 1.7 5.8 4M1.2 7l2.3 2.3L5.8 7", ink(a, 1.3) + ' opacity="0.8"'));

/// Each by its file's name. Numbers lose the zeros nobody needs.
export default new Map([...icons].map(([name, text]) => [`${name}.svg`, text.replace(/(\.\d*?[1-9])0+(?=\D)|\.0+(?=\D)/g, "$1")]));
