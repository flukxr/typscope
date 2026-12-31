//! typscope: compile a Typst document and print its laid-out pages as JSON.
//!
//! The output format is described in FORMAT.md, the options in `USAGE`.

use std::io::{ErrorKind, Read, Write};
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
use typst::layout::{Abs, Frame, FrameItem, Point, Transform};
use typst::math::{EquationElem, MathSize};
use typst::model::Destination;
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{
    Font, FontBook, FontStyle, FontVariant, FontVariations, FontWeight, StandardAxes, TextElem,
};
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

Options, with the environment variables they have in `typst compile`:
      --root <dir>                Project root (default: the input's directory)
      --input <key=value>         Value for sys.inputs; may be repeated
      --font-path <dir>           More fonts; may be repeated
      --ignore-system-fonts       Leave the fonts of the system out
      --ignore-embedded-fonts     Leave the fonts of Typst out
      --package-path <dir>        Local packages
      --package-cache-path <dir>  Cache of downloaded packages
      --cert <file>               Certificate to download packages with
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
    cert: Option<PathBuf>,
    creation_timestamp: Option<i64>,
    fonts_dir: Option<PathBuf>,
    features: Vec<Feature>,
    inputs: Dict,
    version: bool,
    help: bool,
}

fn args() -> Result<Args, String> {
    let mut out = Args::default();
    let mut it = std::env::args_os().skip(1).map(|arg| {
        arg.into_string()
            .map_err(|arg| format!("argument {} is not Unicode", arg.display()))
    });
    let mut positional_only = false;
    while let Some(arg) = it.next().transpose()? {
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
                None => it.next().unwrap_or(Err(format!("{flag} needs a value"))),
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
            "--cert" => out.cert = Some(value()?.into()),
            "--creation-timestamp" => out.creation_timestamp = Some(timestamp(&value()?)?),
            "--fonts-dir" => out.fonts_dir = Some(value()?.into()),
            "--jobs" => {
                value()?;
            }
            "--features" => out.features.extend(features(&value()?)?),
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

fn timestamp(raw: &str) -> Result<i64, String> {
    raw.parse().map_err(|_| format!("invalid timestamp {raw}"))
}

fn features(list: &str) -> Result<Vec<Feature>, String> {
    list.split(',')
        .filter(|name| !name.is_empty())
        .map(|name| match name {
            "html" => Ok(Feature::Html),
            "bundle" => Ok(Feature::Bundle),
            "a11y-extras" => Ok(Feature::A11yExtras),
            other => Err(format!("unknown feature {other}")),
        })
        .collect()
}

/// Fills in what the options leave out from the environment variables that
/// `typst compile` reads, so that both see the same document.
fn environment(args: &mut Args) -> Result<(), String> {
    let var = |name: &str| match std::env::var_os(name) {
        Some(value) if value.is_empty() => Err(format!("{name} is empty")),
        value => Ok(value),
    };
    let text = |name: &str| {
        var(name)?
            .map(|value| value.into_string())
            .transpose()
            .map_err(|_| format!("{name} is not Unicode"))
    };
    let flag = |name: &str| match text(name)?.as_deref() {
        None | Some("false") => Ok(false),
        Some("true") => Ok(true),
        Some(other) => Err(format!("{name} is {other}, not true or false")),
    };
    for (path, name) in [
        (&mut args.root, "TYPST_ROOT"),
        (&mut args.package_path, "TYPST_PACKAGE_PATH"),
        (&mut args.package_cache_path, "TYPST_PACKAGE_CACHE_PATH"),
        (&mut args.cert, "TYPST_CERT"),
        (&mut args.fonts_dir, "TYPSCOPE_FONTS_DIR"),
    ] {
        if path.is_none() {
            *path = var(name)?.map(PathBuf::from);
        }
    }
    if args.font_paths.is_empty()
        && let Some(paths) = var("TYPST_FONT_PATHS")?
    {
        args.font_paths = std::env::split_paths(&paths).collect();
    }
    args.ignore_system_fonts = args.ignore_system_fonts || flag("TYPST_IGNORE_SYSTEM_FONTS")?;
    args.ignore_embedded_fonts = args.ignore_embedded_fonts || flag("TYPST_IGNORE_EMBEDDED_FONTS")?;
    if args.creation_timestamp.is_none() {
        args.creation_timestamp = text("SOURCE_DATE_EPOCH")?
            .map(|raw| timestamp(&raw))
            .transpose()?;
    }
    if args.features.is_empty()
        && let Some(list) = text("TYPST_FEATURES")?
    {
        args.features = features(&list)?;
    }
    Ok(())
}

fn world(args: Args) -> Result<PagedWorld, String> {
    let input = args.input.ok_or("no input file")?;
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let (main, stdin, root) = if input == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|e| e.to_string())?;
        // Typst leaves it out of a file too
        if text.starts_with('\u{feff}') {
            text.remove(0);
        }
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

    let agent = concat!("typscope/", env!("CARGO_PKG_VERSION"));
    let downloader = match args.cert {
        Some(path) => SystemDownloader::with_cert_path(agent, path),
        None => SystemDownloader::new(agent),
    };
    let packages = SystemPackages::from_parts(
        args.package_path
            .map(FsPackages::new)
            .or_else(FsPackages::system_data),
        args.package_cache_path
            .map(FsPackages::new)
            .or_else(FsPackages::system_cache),
        UniversePackages::new(downloader),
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
        Value::Float(f) if f.is_finite() => json!(f),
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

/// The corners of the box around a box from `min` to `max` once transformed,
/// which may have turned or mirrored it.
fn bounds(min: Point, max: Point, ts: Transform) -> (Point, Point) {
    let start = min.transform(ts);
    [Point::new(max.x, min.y), max, Point::new(min.x, max.y)]
        .into_iter()
        .map(|corner| corner.transform(ts))
        .fold((start, start), |(low, high), corner| {
            (low.min(corner), high.max(corner))
        })
}

/// The weight and style a font is set in: those its `variations` ask of a
/// variable font, and otherwise its own.
fn look(own: FontVariant, variations: &FontVariations) -> (u16, &'static str) {
    let axis = |tag| {
        let set = variations.0.iter().rfind(|(name, _)| *name == tag);
        set.map(|(_, value)| *value)
    };
    let weight = axis(StandardAxes::WGHT).map_or(own.weight, FontWeight::from_wght);
    let style = match (axis(StandardAxes::ITAL), axis(StandardAxes::SLNT)) {
        (None, None) => own.style,
        (Some(italic), _) if italic.0 > 0.0 => FontStyle::Italic,
        (_, Some(slant)) if slant.0 != 0.0 => FontStyle::Oblique,
        _ => FontStyle::Normal,
    };
    let style = match style {
        FontStyle::Normal => "normal",
        FontStyle::Italic => "italic",
        FontStyle::Oblique => "oblique",
    };
    (weight.to_number(), style)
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
                    let (weight, style) = look(info.variant, text.font.variations());
                    self.items.push(json!({
                        "t": "text",
                        "x": pt(at.x), "y": pt(at.y),
                        "w": pt(text.width()),
                        "size": pt(text.size),
                        "text": text.text.as_str(),
                        "font": info.family.as_str(),
                        "weight": weight,
                        "style": style,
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
                    let (start, end) = bounds(*pos + rect.min, *pos + rect.max, ts);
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
                    let (start, end) = bounds(*pos, *pos + size.to_point(), ts);
                    self.items.push(json!({
                        "t": "image", "x": pt(start.x), "y": pt(start.y),
                        "w": pt(end.x - start.x), "h": pt(end.y - start.y),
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
                    let (start, end) = bounds(*pos, *pos + size.to_point(), ts);
                    self.items.push(json!({
                        "t": "link", "x": pt(start.x), "y": pt(start.y),
                        "w": pt(end.x - start.x), "h": pt(end.y - start.y), "to": target,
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
        let (weight, style) = look(info.variant, &FontVariations::default());
        list.push(json!({
            "family": info.family.as_str(),
            "weight": weight,
            "style": style,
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

/// Ends the program: it cannot do what it was asked to.
fn fail(message: impl std::fmt::Display) -> ! {
    eprintln!("error: {message}");
    std::process::exit(2);
}

fn print(text: impl std::fmt::Display) {
    let mut stdout = std::io::stdout().lock();
    match writeln!(stdout, "{text}").and_then(|()| stdout.flush()) {
        // A reader that has seen enough, such as `head`, is no error
        Err(error) if error.kind() != ErrorKind::BrokenPipe => {
            fail(format!("cannot write the output: {error}"))
        }
        _ => {}
    }
}

fn main() {
    let mut args = args().unwrap_or_else(|message| fail(message));
    if args.help {
        print(USAGE);
        return;
    }
    if args.version {
        print(Json::Object(header()));
        return;
    }
    environment(&mut args).unwrap_or_else(|message| fail(message));
    let fonts_dir = args.fonts_dir.take();
    let world = world(args).unwrap_or_else(|message| fail(message));
    let warned = typst::compile::<PagedDocument>(&world);
    let mut out = header();
    out.insert("warnings".into(), diagnostics(&warned.warnings));
    let document = match warned.output {
        Ok(document) => document,
        Err(errors) => {
            out.insert("errors".into(), diagnostics(&errors));
            print(Json::Object(out));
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
        let list = write_fonts(&dir, &fonts).unwrap_or_else(|error| {
            fail(format!("cannot write fonts to {}: {error}", dir.display()))
        });
        out.insert("fonts".into(), list);
    }
    print(Json::Object(out));
}

#[cfg(test)]
mod tests {
    use super::*;
    use typst::text::{AxisValue, FontStretch, Tag};

    #[test]
    fn a_variable_font_has_the_look_it_is_set_in() {
        let own = FontVariant::new(FontStyle::Normal, FontWeight::REGULAR, FontStretch::NORMAL);
        let of = |axes: &[(Tag, f32)]| {
            let axes = axes.iter().map(|&(tag, value)| (tag, AxisValue(value)));
            look(own, &FontVariations(axes.collect()))
        };
        assert_eq!(of(&[]), (400, "normal"));
        assert_eq!(of(&[(StandardAxes::WGHT, 700.0)]), (700, "normal"));
        assert_eq!(of(&[(StandardAxes::ITAL, 1.0)]), (400, "italic"));
        assert_eq!(of(&[(StandardAxes::SLNT, -12.0)]), (400, "oblique"));
        assert_eq!(of(&[(StandardAxes::WDTH, 75.0)]), (400, "normal"));
    }
}
