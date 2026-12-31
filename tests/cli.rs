//! Runs the program on small documents set in the fonts it brings itself, so
//! that the results are the same everywhere.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::Value;

/// Variables that would change what the program does.
const VARIABLES: [&str; 10] = [
    "SOURCE_DATE_EPOCH",
    "TYPSCOPE_FONTS_DIR",
    "TYPST_CERT",
    "TYPST_FEATURES",
    "TYPST_FONT_PATHS",
    "TYPST_IGNORE_EMBEDDED_FONTS",
    "TYPST_IGNORE_SYSTEM_FONTS",
    "TYPST_PACKAGE_CACHE_PATH",
    "TYPST_PACKAGE_PATH",
    "TYPST_ROOT",
];

fn typscope(args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_typscope"));
    command.arg("--ignore-system-fonts").args(args);
    for name in VARIABLES {
        command.env_remove(name);
    }
    command
}

/// The output for a document given on stdin.
fn run(source: &str, args: &[&str]) -> Output {
    let mut child = typscope(args)
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(source.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{error}: {}", String::from_utf8_lossy(&output.stderr)))
}

fn items(source: &str, args: &[&str]) -> Vec<Value> {
    let output = run(source, args);
    assert_eq!(output.status.code(), Some(0));
    let mut out = json(&output);
    out["pages"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .flat_map(|page| page["items"].as_array().unwrap().clone())
        .collect()
}

fn of_kind(items: &[Value], kind: &str) -> Vec<Value> {
    items
        .iter()
        .filter(|item| item["t"] == kind)
        .cloned()
        .collect()
}

/// An empty directory of this test's own.
fn directory(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn version_names_the_typst_it_is_built_with() {
    let output = typscope(&["--version"]).output().unwrap();
    let lock = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.lock"));
    let typst = lock
        .split("name = \"typst\"")
        .nth(1)
        .and_then(|rest| rest.split('"').nth(1))
        .unwrap();
    assert_eq!(
        json(&output),
        serde_json::json!({ "format": 1, "typst": typst, "adapter": env!("CARGO_PKG_VERSION") })
    );
}

#[test]
fn text_comes_with_its_place_and_look() {
    let source = "#set page(width: 200pt, height: 100pt, margin: 10pt)\n\
                  #set text(size: 12pt, fill: red)\nSome *bold* text";
    let output = json(&run(source, &[]));
    assert_eq!(output["pages"][0]["width"], 200.0);
    assert_eq!(output["pages"][0]["height"], 100.0);
    let texts = of_kind(output["pages"][0]["items"].as_array().unwrap(), "text");
    let words: Vec<_> = texts
        .iter()
        .map(|text| (text["text"].as_str().unwrap(), text["weight"].as_u64()))
        .collect();
    assert_eq!(
        words,
        [
            ("Some ", Some(400)),
            ("bold", Some(700)),
            (" text", Some(400))
        ]
    );
    let first = &texts[0];
    assert_eq!(first["x"], 10.0);
    assert_eq!(first["size"], 12.0);
    assert_eq!(first["font"], "Libertinus Serif");
    assert_eq!(first["fill"], "#ff4136");
    // Each run starts where the one before it ends
    let end = first["x"].as_f64().unwrap() + first["w"].as_f64().unwrap();
    assert!((texts[1]["x"].as_f64().unwrap() - end).abs() < 0.02);
}

#[test]
fn elements_begin_and_end_around_their_output() {
    let items = items("== Title\n\nText", &[]);
    let start = items
        .iter()
        .position(|item| item["elem"] == "heading")
        .unwrap();
    assert_eq!(items[start]["fields"]["level"], 2);
    let end = items
        .iter()
        .position(|item| item["t"] == "end" && item["id"] == items[start]["id"])
        .unwrap();
    let inside = of_kind(&items[start..end], "text");
    assert_eq!(inside.len(), 1);
    assert_eq!(inside[0]["text"], "Title");
}

#[test]
fn formulas_tell_the_styles_inside_them() {
    let items = items("$bold(x) + bb(R)$", &[]);
    let equation = items
        .iter()
        .find(|item| item["elem"] == "equation")
        .unwrap();
    let children = equation["math"]["fields"]["children"].as_array().unwrap();
    let styles: Vec<_> = children
        .iter()
        .filter(|node| node["elem"] == "styled")
        .collect();
    assert_eq!(styles.len(), 2);
    assert_eq!(styles[0]["fields"]["bold"], true);
    assert_eq!(styles[1]["fields"]["variant"], "double-struck");
}

#[test]
fn links_and_shapes_are_reported() {
    let source =
        "#link(\"https://example.com\")[here]\n#rect(width: 30pt, height: 20pt, fill: blue)";
    let items = items(source, &[]);
    assert_eq!(
        of_kind(&items, "link")[0]["to"]["url"],
        "https://example.com"
    );
    let shape = &of_kind(&items, "shape")[0];
    assert_eq!(shape["kind"], "rect");
    assert_eq!(shape["fill"], "#0074d9");
    let width = shape["x2"].as_f64().unwrap() - shape["x"].as_f64().unwrap();
    assert!((width - 30.0).abs() < 0.02);
}

#[test]
fn a_turned_or_mirrored_item_is_reported_by_the_box_around_it() {
    let shape = |source: &str| {
        let shape = of_kind(&items(source, &[]), "shape").remove(0);
        ["x", "y", "x2", "y2"].map(|key| shape[key].as_f64().unwrap())
    };
    let [x, y, x2, y2] = shape("#rotate(45deg, square(size: 40pt))");
    assert!((x2 - x - 56.57).abs() < 0.02);
    assert!((y2 - y - 56.57).abs() < 0.02);
    assert_eq!(
        shape("#scale(x: -100%, rect(width: 30pt, height: 20pt))"),
        shape("#rect(width: 30pt, height: 20pt)")
    );

    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="20"/>"#;
    let picture = format!("image(bytes({svg:?}), width: 30pt, height: 20pt)");
    let place = |source: &str| {
        let image = of_kind(&items(source, &[]), "image").remove(0);
        ["x", "y", "w", "h"].map(|key| image[key].as_f64().unwrap())
    };
    let [x, y, w, h] = place(&format!("#{picture}"));
    assert_eq!([w, h], [30.0, 20.0]);
    assert_eq!(place(&format!("#rotate(180deg, {picture})")), [x, y, w, h]);
    let [.., w, h] = place(&format!("#rotate(90deg, {picture})"));
    assert_eq!([w, h], [20.0, 30.0]);
}

#[test]
fn numbers_json_lacks_are_not_mistaken_for_none() {
    let items = items("#metadata((float.inf, 1.5, none))", &[]);
    let metadata = items
        .iter()
        .find(|item| item["elem"] == "metadata")
        .unwrap();
    assert_eq!(
        metadata["fields"]["value"],
        serde_json::json!(["float.inf", 1.5, null])
    );
}

#[test]
fn a_byte_order_mark_is_left_out() {
    let items = items("\u{feff}= Title", &[]);
    assert!(items.iter().any(|item| item["elem"] == "heading"));
}

#[test]
fn an_empty_document_has_one_page() {
    let output = json(&run("", &[]));
    assert_eq!(output["pages"].as_array().unwrap().len(), 1);
    assert_eq!(
        json(&run("#pagebreak()", &[]))["pages"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn a_document_that_does_not_compile_exits_with_1() {
    let output = run("#unknown", &[]);
    assert_eq!(output.status.code(), Some(1));
    let output = json(&output);
    assert_eq!(output["errors"][0]["severity"], "error");
    assert_eq!(output["errors"][0]["message"], "unknown variable: unknown");
    assert!(output.get("pages").is_none());
}

#[test]
fn a_wrong_call_exits_with_2() {
    for args in [
        &[][..],
        &["--unknown", "a.typ"],
        &["-x", "a.typ"],
        &["a.typ", "b.typ"],
        &["a.typ", "--root"],
        &["a.typ", "--input", "no-value"],
        &["a.typ", "--creation-timestamp", "soon"],
        &["a.typ", "--features", "unknown"],
    ] {
        let output = typscope(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(output.stderr.starts_with(b"error: "), "{args:?}");
    }
}

#[test]
fn help_is_not_an_error() {
    for flag in ["-h", "--help"] {
        let output = typscope(&[flag]).output().unwrap();
        assert_eq!(output.status.code(), Some(0));
        assert!(String::from_utf8_lossy(&output.stdout).contains("Usage: typscope"));
    }
}

#[test]
fn options_reach_the_document() {
    let source = "#sys.inputs.name #datetime.today().year()";
    for args in [
        &["--input", "name=a=b", "--creation-timestamp", "0"][..],
        &["--input=name=a=b", "--creation-timestamp=0"],
    ] {
        let text: String = of_kind(&items(source, args), "text")
            .iter()
            .map(|item| item["text"].as_str().unwrap())
            .collect();
        assert_eq!(text, "a=b 1970");
    }
}

#[test]
fn files_are_read_from_the_root() {
    let root = directory("root");
    std::fs::create_dir(root.join("chapters")).unwrap();
    std::fs::write(root.join("shared.typ"), "Shared").unwrap();
    let input = root.join("chapters/main.typ");
    std::fs::write(&input, "#include \"/shared.typ\"").unwrap();
    let input = input.to_str().unwrap();

    let output = typscope(&[input, "--root", root.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let page = &json(&output)["pages"][0];
    assert_eq!(
        of_kind(page["items"].as_array().unwrap(), "text")[0]["text"],
        "Shared"
    );
    // Without it the root is the directory of the document
    let output = typscope(&[input]).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn variables_of_typst_stand_in_for_options() {
    let root = directory("variables");
    std::fs::create_dir(root.join("chapters")).unwrap();
    std::fs::write(root.join("shared.typ"), "#datetime.today().year()").unwrap();
    let input = root.join("chapters/main.typ");
    std::fs::write(&input, "#include \"/shared.typ\"").unwrap();
    let with = |args: &[&str], variables: &[(&str, &str)]| {
        let mut command = typscope(&[&[input.to_str().unwrap()], args].concat());
        command.env("TYPST_ROOT", &root);
        command.envs(variables.iter().copied());
        command.output().unwrap()
    };
    let year = |output: &Output| {
        let items = json(output)["pages"][0]["items"].clone();
        of_kind(items.as_array().unwrap(), "text")[0]["text"].clone()
    };

    let epoch = ("SOURCE_DATE_EPOCH", "0");
    assert_eq!(year(&with(&[], &[epoch])), "1970");
    // An option goes first
    assert_eq!(
        year(&with(&["--creation-timestamp", "86400000"], &[epoch])),
        "1972"
    );
    // Nothing to set the text in
    let output = with(&[], &[("TYPST_IGNORE_EMBEDDED_FONTS", "true")]);
    let items = json(&output)["pages"][0]["items"].clone();
    assert!(of_kind(items.as_array().unwrap(), "text").is_empty());

    for wrong in [
        ("SOURCE_DATE_EPOCH", "soon"),
        ("TYPST_FEATURES", "unknown"),
        ("TYPST_IGNORE_EMBEDDED_FONTS", "1"),
        ("TYPST_ROOT", ""),
    ] {
        assert_eq!(with(&[], &[wrong]).status.code(), Some(2), "{wrong:?}");
    }
}

#[test]
fn a_reader_may_stop_early() {
    let mut child = typscope(&["-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    child.stdin.take().unwrap().write_all(b"Text").unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
}

#[test]
fn fonts_are_written_where_asked() {
    let source = "Text *bold* `code`";
    let by_option = directory("fonts-option");
    let listed = json(&run(source, &["--fonts-dir", by_option.to_str().unwrap()]));
    let fonts = listed["fonts"].as_array().unwrap();
    let names: Vec<_> = fonts
        .iter()
        .map(|font| (font["family"].as_str().unwrap(), font["weight"].as_u64()))
        .collect();
    assert_eq!(
        names,
        [
            ("Libertinus Serif", Some(400)),
            ("Libertinus Serif", Some(700)),
            ("DejaVu Sans Mono", Some(400)),
        ]
    );
    for font in fonts {
        let file = by_option.join(font["file"].as_str().unwrap());
        assert!(std::fs::metadata(file).unwrap().len() > 10_000);
    }

    let by_variable = directory("fonts-variable");
    std::fs::write(by_variable.join("a.typ"), source).unwrap();
    let output = typscope(&[by_variable.join("a.typ").to_str().unwrap()])
        .env("TYPSCOPE_FONTS_DIR", &by_variable)
        .output()
        .unwrap();
    assert_eq!(json(&output)["fonts"], listed["fonts"]);

    let missing = by_option.join("missing");
    let output = run(source, &["--fonts-dir", missing.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(2));
    assert!(json(&run(source, &[])).get("fonts").is_none());
}
