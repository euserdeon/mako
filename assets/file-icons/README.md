# Icons of files

The icon of each kind of file, for 136 extensions. They are Mako's own drawings: no picture, logo or
file of anybody else. `<name>.svg` is the drawing, with the word `NAME` where the extension is
written, in Mako iPanema; `<name>-small.svg` is the same without letters, for sizes at which they
could not be read. `files.json` says which extensions each one is for.

```powershell
node build.js
```

It needs [`@resvg/resvg-js`](https://www.npmjs.com/package/@resvg/resvg-js) and writes
`shell/finder-render/src/file_art/`, which the program carries: `art.bin` has the pictures and
`table.rs` says where each one is.

- **Another extension of a kind there is:** add it to `files.json` and run `build.js`.
- **Another kind:** add its two drawings, 512 a side, and its line in `files.json`.
