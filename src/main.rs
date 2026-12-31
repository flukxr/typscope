//! typscope: compile a Typst document and print its laid-out pages as JSON.
//!
//! The output format is described in FORMAT.md, the options in `USAGE`.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use codex::styling::MathVariant;
use serde_json::{Map, Value as Json, json};
use typst::diag::{FileResult, Severity, SourceDiagnostic};
use typst::foundations::{
    Bytes, Content, Datetime, Dict, Duration, IntoValue, Repr, SequenceElem, Str, StyleChain,
    StyledElem, Styles, Value,
};
use typst::introspection::Tag;
use typst::layout::{Abs, Frame, FrameItem, Transform};
use typst::math::{EquationElem, MathSize};
use typst::model::Destination;
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook, TextElem};
use typst::utils::LazyHash;
use typst::visualize::{Geometry, Paint};
use typst::{Feature, Features, Library, LibraryExt, World};
use typst_kit::datetime::Time;
use typst_kit::downloader::SystemDownloader;
use typst_kit::files::{FileStore, FsRoot, SystemFiles};
use typst_kit::fonts::{self, FontStore};
use typst_kit::packages::{FsPackages, SystemPackages, UniversePackages};
use typst_layout::PagedDocument;

/// The exact Typst release this build embeds; Cargo.toml pins the crates to it.
const TYPST_VERSION: &str = "0.15.1";
/// Version of the JSON output format, raised on every breaking change to it.
const FORMAT: u32 = 1;

const USAGE: &str = "\
Prints the pages Typst lays a document out on, as JSON.

Usage: typscope <input.typ | -> [options]

Options, as those of `typst compile`:
      --root <dir>                Project root (default: the input's directory)
      --input <key=value>         Value for sys.inputs; may be repeated
      --font-path <dir>           More fonts; may be repeated
      --ignore-system-fonts       Leave the fonts of the system out
      --ignore-embedded-fonts     Leave the fonts of Typst out
      --package-path <dir>        Local packages
      --package-cache-path <dir>  Cache of downloaded packages
      --creation-timestamp <s>    Date the document sees, in seconds of Unix time
      --features <list>           Features of Typst in development, with commas
      --jobs <n>                  Accepted, not used

      --fonts-dir <dir>           Write the fonts the text is set in to this
                                  directory, which exists, and list them
                                  (also TYPSCOPE_FONTS_DIR)
  -V, --version                   Versions of the format, Typst and typscope
  -h, --help                      This text

Exit codes: 0, or 1 when the document does not compile (the JSON then has
`errors`), or 2 when typscope was called wrongly.";

struct PagedWorld {
    library: LazyHash<Library>,
    fonts: FontStore,
    files: Mutex<FileStore<SystemFiles>>,
    main: FileId,
    /// The document read from stdin, when the input is `-`.
    stdin: Option<Source>,
    time: Time,
}

impl World for PagedWorld {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }
    fn book(&self) -> &LazyHash<FontBook> {
        self.fonts.book()
    }
    fn main(&self) -> FileId {
        self.main
    }
    fn source(&self, id: FileId) -> FileResult<Source> {
        match &self.stdin {
            Some(source) if id == self.main => Ok(source.clone()),
            _ => self.files.lock().unwrap().source(id),
        }
    }
    fn file(&self, id: FileId) -> FileResult<Bytes> {
        match &self.stdin {
            Some(source) if id == self.main => Ok(Bytes::from_string(source.text().to_owned())),
            _ => self.files.lock().unwrap().file(id),
        }
    }
    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.font(index)
    }
    fn today(&self, offset: Option<Duration>) -> Option<Datetime> {
        self.time.today(offset)
    }
}

#[derive(Default)]
struct Args {
    input: Option<String>,
    root: Option<PathBuf>,
    font_paths: Vec<PathBuf>,
    ignore_system_fonts: bool,
    ignore_embedded_fonts: bool,
    package_path: Option<PathBuf>,
    package_cache_path: Option<PathBuf>,
    creation_timestamp: Option<i64>,
    fonts_dir: Option<PathBuf>,
    features: Vec<Feature>,
    inputs: Dict,
    version: bool,
    help: bool,
}

fn args() -> Result<Args, String> {
    let mut out = Args::default();
    let mut it = std::env::args().skip(1);
    let mut positional_only = false;
    while let Some(arg) = it.next() {
        if positional_only || !arg.starts_with('-') || arg == "-" {
            if out.input.replace(arg.clone()).is_some() {
                return Err(format!("unexpected argument {arg}"));
            }
            continue;
        }
        if arg == "--" {
            positional_only = true;
            continue;
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) => (flag.to_owned(), Some(value.to_owned())),
            None => (arg.clone(), None),
        };
        let mut value = || -> Result<String, String> {
            match &inline {
                Some(value) => Ok(value.clone()),
                None => it.next().ok_or(format!("{flag} needs a value")),
            }
        };
        match flag.as_str() {
            "-V" | "--version" => out.version = true,
            "-h" | "--help" => out.help = true,
            "--root" => out.root = Some(value()?.into()),
            "--font-path" => out.font_paths.push(value()?.into()),
            "--ignore-system-fonts" => out.ignore_system_fonts = true,
            "--ignore-embedded-fonts" => out.ignore_embedded_fonts = true,
            "--package-path" => out.package_path = Some(value()?.into()),
            "--package-cache-path" => out.package_cache_path = Some(value()?.into()),
            "--creation-timestamp" => {
                let raw = value()?;
                out.creation_timestamp = Some(
                    raw.parse()
                        .map_err(|_| format!("invalid timestamp {raw}"))?,
                );
            }
            "--fonts-dir" => out.fonts_dir = Some(value()?.into()),
            "--jobs" => {
                value()?;
            }
            "--features" => {
                for name in value()?.split(',').filter(|name| !name.is_empty()) {
                    out.features.push(match name {
                        "html" => Feature::Html,
                        "bundle" => Feature::Bundle,
                        "a11y-extras" => Feature::A11yExtras,
                        other => return Err(format!("unknown feature {other}")),
                    });
                }
            }
            "--input" => {
                let pair = value()?;
                let (key, entry) = pair.split_once('=').ok_or("--input expects key=value")?;
                out.inputs
                    .insert(Str::from(key), Str::from(entry).into_value());
            }
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    Ok(out)
}

fn world(args: Args) -> Result<PagedWorld, String> {
    let input = args.input.ok_or("no input file")?;
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let (main, stdin, root) = if input == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|e| e.to_string())?;
        let root = match args.root {
            Some(root) => std::path::absolute(root).map_err(|e| e.to_string())?,
            None => cwd,
        };
        let vpath = VirtualPath::new("<stdin>").map_err(|e| format!("{e:?}"))?;
        let main = RootedPath::new(VirtualRoot::Project, vpath).intern();
        (main, Some(Source::new(main, text)), root)
    } else {
        let input = std::path::absolute(&input).map_err(|e| e.to_string())?;
        let root = match args.root {
            Some(root) => std::path::absolute(root).map_err(|e| e.to_string())?,
            None => input.parent().map(Path::to_path_buf).unwrap_or(cwd),
        };
        let vpath = VirtualPath::virtualize(&root, &input).map_err(|_| {
            format!(
                "input {} is outside the root {}",
                input.display(),
                root.display()
            )
        })?;
        (
            RootedPath::new(VirtualRoot::Project, vpath).intern(),
            None,
            root,
        )
    };

    let mut fonts = FontStore::new();
    for path in &args.font_paths {
        fonts.extend(fonts::scan(path));
    }
    if !args.ignore_system_fonts {
        fonts.extend(fonts::system());
    }
    if !args.ignore_embedded_fonts {
        fonts.extend(fonts::embedded());
    }

    let env_dir = |name: &str| std::env::var_os(name).map(FsPackages::new);
    let packages = SystemPackages::from_parts(
        args.package_path
            .map(FsPackages::new)
            .or_else(|| env_dir("TYPST_PACKAGE_PATH"))
            .or_else(FsPackages::system_data),
        args.package_cache_path
            .map(FsPackages::new)
            .or_else(|| env_dir("TYPST_PACKAGE_CACHE_PATH"))
            .or_else(FsPackages::system_cache),
        UniversePackages::new(SystemDownloader::new(concat!(
            "typscope/",
            env!("CARGO_PKG_VERSION")
        ))),
    );
    let files = SystemFiles::new(FsRoot::new(root), packages);
    let time = match args.creation_timestamp {
        Some(seconds) => Time::fixed_timestamp(seconds).map_err(|e| e.to_string())?,
        None => Time::system(),
    };
    let library = Library::builder()
        .with_inputs(args.inputs)
        .with_features(args.features.into_iter().collect::<Features>())
        .build();

    Ok(PagedWorld {
        library: LazyHash::new(library),
        fonts,
        files: Mutex::new(FileStore::new(files)),
        main,
        stdin,
        time,
    })
}

fn pt(abs: Abs) -> f64 {
    (abs.to_pt() * 100.0).round() / 100.0
}

fn paint(paint: &Paint) -> Json {
    match paint {
        Paint::Solid(color) => json!(color.to_hex().as_str()),
        Paint::Gradient(_) => json!("gradient"),
        Paint::Tiling(_) => json!("tiling"),
    }
}

/// A field value as JSON: simple values as they are, content by its element
/// and plain text, anything else by its representation.
fn value(v: &Value) -> Json {
    match v {
        Value::None => Json::Null,
        Value::Auto => json!("auto"),
        Value::Bool(b) => json!(b),
        Value::Int(i) => json!(i),
        Value::Float(f) => json!(f),
        Value::Str(s) => json!(s.as_str()),
        Value::Label(l) => json!(format!("<{}>", l.resolve())),
        Value::Content(c) => content(c),
        Value::Array(a) => Json::Array(a.iter().map(value).collect()),
        Value::Dict(d) => Json::Object(d.iter().map(|(k, v)| (k.to_string(), value(v))).collect()),
        other => json!(other.repr().as_str()),
    }
}

fn content(c: &Content) -> Json {
    json!({ "elem": c.func().name(), "text": c.plain_text().as_str() })
}

/// Content of a formula with all that is in it: `{ elem, fields }`, down to
/// its symbols. Sequences in sequences are joined into one. Typst's code sees
/// that content is `styled`, but not how; here a `styled` node has the styles
/// it sets, and one that sets none a formula shows is left out.
fn tree(c: &Content) -> Json {
    if let Some(styled) = c.to_packed::<StyledElem>() {
        let mut fields = math_styles(&styled.styles);
        let child = tree(&styled.child);
        if fields.is_empty() {
            return child;
        }
        fields.insert("child".into(), child);
        return json!({ "elem": "styled", "fields": fields });
    }
    if let Some(sequence) = c.to_packed::<SequenceElem>() {
        let mut children = Vec::new();
        for child in &sequence.children {
            match tree(child) {
                Json::Object(mut node) if node["elem"] == "sequence" => {
                    if let Json::Array(inner) = node["fields"]["children"].take() {
                        children.extend(inner);
                    }
                }
                node => children.push(node),
            }
        }
        return json!({ "elem": "sequence", "fields": { "children": children } });
    }
    let fields: Map<String, Json> = c
        .fields()
        .iter()
        .map(|(key, field)| (key.to_string(), tree_value(field)))
        .collect();
    json!({ "elem": c.func().name(), "fields": fields })
}

fn tree_value(v: &Value) -> Json {
    match v {
        Value::Content(c) => tree(c),
        Value::Array(a) => Json::Array(a.iter().map(tree_value).collect()),
        Value::Symbol(s) => json!(s.get()),
        other => value(other),
    }
}

/// The styles of a formula `styles` sets: `bold`, `italic` and `variant`, as
/// `bold(..)`, `upright(..)` and `bb(..)` do, the `size` that `display(..)`
/// forces, and the `fill` of text.
fn math_styles(styles: &Styles) -> Map<String, Json> {
    let chain = StyleChain::new(styles);
    let mut out = Map::new();
    if chain.has(EquationElem::bold) {
        out.insert("bold".into(), json!(chain.get(EquationElem::bold)));
    }
    if chain.has(EquationElem::italic) {
        out.insert("italic".into(), json!(chain.get(EquationElem::italic)));
    }
    if chain.has(EquationElem::variant) {
        out.insert(
            "variant".into(),
            json!(chain.get(EquationElem::variant).map(variant)),
        );
    }
    if chain.has(EquationElem::size) {
        out.insert(
            "size".into(),
            json!(match chain.get(EquationElem::size) {
                MathSize::Display => "display",
                MathSize::Text => "inline",
                MathSize::Script => "script",
                MathSize::ScriptScript => "sscript",
            }),
        );
    }
    if chain.has(TextElem::fill) {
        out.insert("fill".into(), paint(chain.get_ref(TextElem::fill)));
    }
    out
}

fn variant(variant: MathVariant) -> &'static str {
    match variant {
        MathVariant::Plain => "serif",
        MathVariant::Fraktur => "fraktur",
        MathVariant::SansSerif => "sans-serif",
        MathVariant::Monospace => "monospace",
        MathVariant::DoubleStruck => "double-struck",
        MathVariant::Chancery => "calligraphic",
        MathVariant::Roundhand => "script",
        // The codex of another Typst release may have more
        _ => "other",
    }
}

/// The fonts the text is set in, each once, in the order they are first used.
type UsedFonts = Vec<Font>;

struct Out<'a> {
    items: Vec<Json>,
    fonts: &'a mut UsedFonts,
}

impl Out<'_> {
    fn frame(&mut self, frame: &Frame, ts: Transform) {
        for (pos, item) in frame.items() {
            let at = pos.transform(ts);
            match item {
                FrameItem::Group(group) => {
                    let inner = ts
                        .pre_concat(Transform::translate(pos.x, pos.y))
                        .pre_concat(group.transform);
                    self.frame(&group.frame, inner);
                }
                FrameItem::Text(text) => {
                    let font = text.font.font();
                    if !self.fonts.contains(font) {
                        self.fonts.push(font.clone());
                    }
                    let info = font.info();
                    self.items.push(json!({
                        "t": "text",
                        "x": pt(at.x), "y": pt(at.y),
                        "w": pt(text.width()),
                        "size": pt(text.size),
                        "text": text.text.as_str(),
                        "font": info.family.as_str(),
                        "weight": info.variant.weight.to_number(),
                        "style": format!("{:?}", info.variant.style).to_lowercase(),
                        "fill": paint(&text.fill),
                        "lang": text.lang.as_str(),
                    }));
                }
                FrameItem::Shape(shape, _) => {
                    let rect = shape.bbox(false);
                    let kind = match shape.geometry {
                        Geometry::Line(_) => "line",
                        Geometry::Rect(_) => "rect",
                        Geometry::Curve(_) => "curve",
                    };
                    let start = (*pos + rect.min).transform(ts);
                    let end = (*pos + rect.max).transform(ts);
                    self.items.push(json!({
                        "t": "shape", "kind": kind,
                        "x": pt(start.x), "y": pt(start.y), "x2": pt(end.x), "y2": pt(end.y),
                        "fill": shape.fill.as_ref().map(paint),
                        "stroke": shape.stroke.as_ref().map(|s| json!({
                            "paint": paint(&s.paint), "width": pt(s.thickness),
                        })),
                    }));
                }
                FrameItem::Image(_, size, _) => {
                    self.items.push(json!({
                        "t": "image", "x": pt(at.x), "y": pt(at.y), "w": pt(size.x), "h": pt(size.y),
                    }));
                }
                FrameItem::Link(dest, size) => {
                    let target = match dest {
                        Destination::Url(url) => json!({ "url": url.as_str() }),
                        Destination::Position(p) => {
                            json!({ "page": p.page.get(), "x": pt(p.point.x), "y": pt(p.point.y) })
                        }
                        Destination::Location(loc) => json!({ "id": format!("{:x}", loc.hash()) }),
                    };
                    self.items.push(json!({
                        "t": "link", "x": pt(at.x), "y": pt(at.y),
                        "w": pt(size.x), "h": pt(size.y), "to": target,
                    }));
                }
                FrameItem::Tag(Tag::Start(elem, _)) => {
                    let mut fields = Map::new();
                    for (key, field) in elem.fields().iter() {
                        fields.insert(key.to_string(), value(field));
                    }
                    let mut start = json!({
                        "t": "start",
                        "elem": elem.func().name(),
                        "id": elem.location().map(|l| format!("{:x}", l.hash())),
                        "x": pt(at.x), "y": pt(at.y),
                        "fields": fields,
                    });
                    if let Some(equation) = elem.to_packed::<EquationElem>() {
                        start["math"] = tree(&equation.body);
                    }
                    self.items.push(start);
                }
                FrameItem::Tag(Tag::End(loc, _, _)) => {
                    self.items
                        .push(json!({ "t": "end", "id": format!("{:x}", loc.hash()) }));
                }
            }
        }
    }
}

fn diagnostics(list: &[SourceDiagnostic]) -> Json {
    Json::Array(
        list.iter()
            .map(|d| {
                json!({
                    "severity": match d.severity { Severity::Error => "error", Severity::Warning => "warning" },
                    "message": d.message.as_str(),
                    "hints": d.hints.iter().map(|h| h.v.as_str()).collect::<Vec<_>>(),
                })
            })
            .collect(),
    )
}

/// Writes each font to its own file in `dir` and lists them. The file is the
/// whole font, or the collection the font is at `index` in.
fn write_fonts(dir: &Path, fonts: &[Font]) -> std::io::Result<Json> {
    let mut list = Vec::new();
    for (number, font) in fonts.iter().enumerate() {
        let file = format!("{number}.font");
        std::fs::write(dir.join(&file), font.data())?;
        let info = font.info();
        list.push(json!({
            "family": info.family.as_str(),
            "weight": info.variant.weight.to_number(),
            "style": format!("{:?}", info.variant.style).to_lowercase(),
            "file": file,
            "index": font.index(),
        }));
    }
    Ok(Json::Array(list))
}

fn header() -> Map<String, Json> {
    let mut out = Map::new();
    out.insert("format".into(), json!(FORMAT));
    out.insert("typst".into(), json!(TYPST_VERSION));
    out.insert("adapter".into(), json!(env!("CARGO_PKG_VERSION")));
    out
}

fn main() {
    let args = match args() {
        Ok(args) => args,
        Err(message) => {
            eprintln!("error: {message}");
            std::process::exit(2);
        }
    };
    if args.help {
        println!("{USAGE}");
        return;
    }
    if args.version {
        println!("{}", Json::Object(header()));
        return;
    }
    let fonts_dir = args
        .fonts_dir
        .clone()
        .or_else(|| std::env::var_os("TYPSCOPE_FONTS_DIR").map(PathBuf::from));
    let world = match world(args) {
        Ok(world) => world,
        Err(message) => {
            eprintln!("error: {message}");
            std::process::exit(2);
        }
    };
    let warned = typst::compile::<PagedDocument>(&world);
    let mut out = header();
    out.insert("warnings".into(), diagnostics(&warned.warnings));
    let document = match warned.output {
        Ok(document) => document,
        Err(errors) => {
            out.insert("errors".into(), diagnostics(&errors));
            println!("{}", Json::Object(out));
            std::process::exit(1);
        }
    };
    let mut fonts = UsedFonts::new();
    let pages: Vec<Json> = document
        .pages()
        .iter()
        .map(|page| {
            let mut items = Out {
                items: Vec::new(),
                fonts: &mut fonts,
            };
            items.frame(&page.frame, Transform::identity());
            json!({
                "width": pt(page.frame.width()),
                "height": pt(page.frame.height()),
                "items": items.items,
            })
        })
        .collect();
    out.insert("pages".into(), Json::Array(pages));
    if let Some(dir) = fonts_dir {
        match write_fonts(&dir, &fonts) {
            Ok(list) => out.insert("fonts".into(), list),
            Err(error) => {
                eprintln!("error: cannot write fonts to {}: {error}", dir.display());
                std::process::exit(2);
            }
        };
    }
    println!("{}", Json::Object(out));
}
