# typscope

Prints where [Typst](https://typst.app) put everything on the page, as JSON:
each run of text with its position, font, size, weight and colour; shapes,
images and links; and where each heading, paragraph, list item or other element
begins and ends, with its fields as Typst resolved them. The Typst CLI does not
report this.

This project is not affiliated with or endorsed by Typst GmbH.

```sh
typscope document.typ > document.json
```

For `Some *bold* text.` the runs of text are:

```json
{ "t": "text", "x": 70.87, "y": 78.1, "w": 27.24, "text": "Some ", "font": "Libertinus Serif", "size": 11, "weight": 400, "style": "normal", "fill": "#000000", "lang": "en" }
{ "t": "text", "x": 98.1, "y": 78.1, "w": 21.88, "text": "bold", "font": "Libertinus Serif", "size": 11, "weight": 700, "style": "normal", "fill": "#000000", "lang": "en" }
{ "t": "text", "x": 119.98, "y": 78.1, "w": 22.35, "text": " text.", "font": "Libertinus Serif", "size": 11, "weight": 400, "style": "normal", "fill": "#000000", "lang": "en" }
```

[FORMAT.md](https://github.com/flukxr/typscope/blob/main/FORMAT.md) describes
the whole output.

## Install

```sh
npm install --global @flukxr/typscope   # Windows, macOS and Linux, x64 and ARM64
cargo install typscope --locked         # built from source, with Rust 1.92 or later
```

On Linux the build from source needs the headers of OpenSSL, or
`--features vendor-openssl`.

typscope lays documents out by itself and needs no other Typst. Each version
embeds one Typst release: this one 0.15.1. `typscope --version` tells which.

## Use

The options are those of `typst compile`: `--root`, `--input`, `--font-path`
and others, listed by `typscope --help`, with the same environment variables,
such as `TYPST_ROOT` and `TYPST_FONT_PATHS`. An input of `-` reads the document
from stdin. `--fonts-dir <dir>` also writes out the fonts the text is set in.

The exit code is 0, or 1 when the document does not compile (the JSON then has
`errors`), or 2 when typscope was called wrongly.

From Node.js use it through
[`@flukxr/typst-api`](https://www.npmjs.com/package/@flukxr/typst-api), 1.1.0 or
later, whose `layout()` finds typscope installed next to it and has types for
the output:

```sh
npm install @flukxr/typst-api @flukxr/typst-cli @flukxr/typscope
```

```js
import { createTypst } from "@flukxr/typst-api";

const typst = await createTypst();
const { layout } = await typst.layout("document.typ");
for (const item of layout.pages[0].items) {
  if (item.t === "text") console.log(item.text, item.x, item.y);
}
```

`layout()` needs typscope and the Typst compiler to be of the same release.

## Development

```sh
cargo test
node npm/build.mjs win32-x64 target/release/typscope.exe   # packs the npm package of a platform
node npm/build.mjs launcher                                # and the one people install
node npm/check.mjs                                         # installs both and tries them
```

## Licence

[MIT](LICENSE). The programs in the npm packages also contain Typst (Apache 2.0),
its fonts and other libraries, whose licences are in `LICENSES.txt` beside each.
