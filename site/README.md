# Mako's landing page

One page, Vite and TypeScript, no framework.

```powershell
npm install
npm run dev      # http://localhost:5199
npm test
npm run build    # writes dist/
```

`src/page/highlights.ts` runs the cards that pass by themselves. Each one plays a film from
`public/media/`: `<name>.webm` and `.mp4`, with `<name>.webp` as its picture and `-tall` for narrow
screens. To use a real recording, replace those files (5 seconds, 1920×1036 and 720×900).

`record/` makes the films from scenes of `<mako-glass>`: `shows.ts` says what their pieces do, `stage.ts`
moves them like drops and `record.ts` films them with ffmpeg and a Chromium without a window.

```powershell
npm run record        # all of them, or: npm run record dock finder
```

`src/switch/` is the section where a MacBook turns into an Acer running Mako: two laptops modelled in
code with three.js, loaded after the hero is idle. Its screens are in `public/screens/`.

## Deploying to Vercel

Import the repository and set **Root Directory** to `site`. `vercel.json` holds the rest.

## `<mako-glass>`

A scene with Mako's Liquid Glass on top of it. WebGL cannot read the page behind a canvas, so the
element paints its own backdrop (`painter`) and refracts that. Children marked `data-glass`
(`dock`, `clear`, `standard`, `tile`, `mark` or `text`) become lenses where the page lays them out.

- One WebGL2 context serves every scene, and only the area around the glass is redrawn.
- A frame is drawn only when something changes, and never off-screen.
- Without WebGL2 the scene gets `data-flat`, and CSS blur takes over.

The shaders in `src/glass/shaders` are ports of `dock_glass.hlsl` and `menu_glass.hlsl`. When those
change, change these too (`mark.glsl` and `text.glsl` are the site's own: Mako's face and a line of text, in the Dock's glass) and run the comparison below. Not ported: the adaptive styles, the opening
morph, side Docks, and the cursor exclusion.

## Comparing with the app

`parity/` runs the app's own HLSL in Direct3D 11, off-screen, on the same backdrop as the page.

```powershell
cargo run --release --manifest-path parity/Cargo.toml
```

Then run `npm run dev` and open `http://localhost:5199/parity/index.html`.

## Text

Every word is in `src/i18n/en.ts`; `src/page.html` refers to it by key.
