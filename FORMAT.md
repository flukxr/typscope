# Output format, version 1

`typscope <input> [world options]` prints one JSON object on stdout.

```ts
interface PagedOutput {
  format: 1;
  /** Exact Typst release typscope embeds, such as "0.15.1". */
  typst: string;
  /** Version of typscope. */
  adapter: string;
  warnings: Diagnostic[];
  /** Present when the document does not compile; exit code 1. */
  errors?: Diagnostic[];
  /** Present when it compiles; exit code 0. */
  pages?: Page[];
  /**
   * With `--fonts-dir`: the fonts the text is set in, in the order they are
   * first used.
   */
  fonts?: FontFile[];
}

/**
 * A variable font is listed once, with the weight and style it has by itself;
 * the text items tell which it is set in.
 */
interface FontFile {
  family: string;
  /** 100–900. */
  weight: number;
  style: "normal" | "italic" | "oblique";
  /** The file written to the directory: the font as Typst read it. */
  file: string;
  /** The font's place in the file, for a collection; 0 otherwise. */
  index: number;
}

interface Diagnostic {
  severity: "error" | "warning";
  message: string;
  hints: string[];
}

interface Page {
  width: number;
  height: number;
  /** In the order Typst laid them out. */
  items: Item[];
}

type Item = Text | Shape | Image | Link | Start | End;
```

`--fonts-dir <dir>`, or the environment variable `TYPSCOPE_FONTS_DIR`,
names an existing directory to write those fonts to.

`typscope --version` prints only `{ format, typst, adapter }`.

Lengths are in points, rounded to 0.01. Positions are absolute on the page,
from its top left corner, with every enclosing transform applied: a shape,
image or link that is rotated, scaled or skewed is reported by the upright box
around it. Only the `w` and `size` of text and the `width` of a stroke are
those before any transform. Colours are `#rrggbb` or `#rrggbbaa`; a gradient or tiling is written as
`"gradient"` or `"tiling"`.

## Items

```ts
/** A run of shaped text. `y` is its baseline. */
interface Text {
  t: "text";
  x: number;
  y: number;
  /** Advance width of the run, before any transform. */
  w: number;
  /** Before any transform. */
  size: number;
  text: string;
  /** Font family, as Typst names it. */
  font: string;
  /** 100–900; of a variable font any number between. */
  weight: number;
  style: "normal" | "italic" | "oblique";
  fill: string;
  /** ISO 639 language code. */
  lang: string;
}

/** A line, rectangle or curve, by its bounding box without stroke. */
interface Shape {
  t: "shape";
  kind: "line" | "rect" | "curve";
  x: number;
  y: number;
  x2: number;
  y2: number;
  fill: string | null;
  stroke: { paint: string; width: number } | null;
}

interface Image {
  t: "image";
  x: number;
  y: number;
  w: number;
  h: number;
}

interface Link {
  t: "link";
  x: number;
  y: number;
  w: number;
  h: number;
  to: { url: string } | { page: number; x: number; y: number } | { id: string };
}

/**
 * Where an element Typst can locate begins: a heading, paragraph, list item,
 * table cell, figure, footnote, `strong`, `link`, ... Everything up to the
 * `End` with the same `id` is that element's output.
 */
interface Start {
  t: "start";
  /** Element name, such as "heading" or "par". */
  elem: string;
  /** Location of the element; stable within one output. */
  id: string | null;
  x: number;
  y: number;
  /** The element's fields as Typst resolved them. */
  fields: Record<string, Value>;
  /** Of an `equation`: its body with the styles in it. */
  math?: FormulaNode;
}

interface End {
  t: "end";
  id: string;
}
```

Field values: `none` is `null`, `auto` is `"auto"`, booleans, integers,
finite floats and strings are themselves, a label is `"<name>"`, content is
`{ elem, text }` with its element and plain text, arrays and dictionaries
recurse, and any other value is its Typst representation, such as `"0.65em"`.

## Formulas

```ts
/** An element of a formula with the fields set on it. */
interface FormulaNode {
  /** Element name, such as "symbol", "attach", "sequence" or "styled". */
  elem: string;
  /** As field values above, but content is a `FormulaNode` too. */
  fields: Record<string, FormulaValue>;
}

/** The fields of a `styled` node: only the styles it sets are present. */
interface FormulaStyles {
  child: FormulaNode;
  bold?: boolean;
  /** `null` leaves it to each letter, as when nothing sets it. */
  italic?: boolean | null;
  variant?:
    | "serif"
    | "sans-serif"
    | "fraktur"
    | "monospace"
    | "double-struck"
    /** `cal(..)` */
    | "calligraphic"
    /** `scr(..)` */
    | "script"
    /** One this version of typscope has no name for. */
    | "other"
    | null;
  /** What `display(..)`, `inline(..)`, `script(..)` and `sscript(..)` force. */
  size?: "display" | "inline" | "script" | "sscript";
  /** Colour of the text, as in `Text`. */
  fill?: string;
}
```

Typst's own code sees that content is `styled`, but not which styles it has,
so `bold(x)` and `bb(x)` look the same to it. Styles nest: the innermost one
that sets a field holds. A `styled` node that sets none of these is left out,
and so are the borders between nested sequences.

## Compatibility

Additive changes (a new item field, a new item kind) keep the format
version; readers ignore what they do not know. Removing or changing the
meaning of a field raises it.
