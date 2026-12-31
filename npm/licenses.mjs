// The licences of all that is linked into a build, as one text.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import path from "node:path";

const ROOT = path.join(import.meta.dirname, "..");
const LICENCE_FILE = /^(licen[cs]e|copying|copyright|notice|unlicense)/i;
const RULE = "=".repeat(78);

const run = (command, args) =>
  execFileSync(command, args, {
    cwd: ROOT,
    encoding: "utf8",
    maxBuffer: 2 ** 30,
  });
const textOf = (file) =>
  readFileSync(file, "utf8").replaceAll("\r\n", "\n").trim();

/** The crates a build for `triple` links, by their `Cargo.toml`. */
function linkedCrates(triple) {
  const { packages, resolve } = JSON.parse(
    run("cargo", [
      "metadata",
      "--format-version=1",
      "--locked",
      `--filter-platform=${triple}`,
      "--features=vendor-openssl",
    ]),
  );
  const nodes = new Map(resolve.nodes.map((node) => [node.id, node]));
  const linked = new Set();
  const visit = (id) => {
    if (linked.has(id)) return;
    linked.add(id);
    for (const { name, pkg, dep_kinds } of nodes.get(id).deps)
      // openssl_src builds the OpenSSL that openssl-sys then links
      if (name === "openssl_src" || dep_kinds.some(({ kind }) => kind === null))
        visit(pkg);
  };
  visit(resolve.root);
  linked.delete(resolve.root);
  return packages
    .filter(({ id }) => linked.has(id))
    .sort((a, b) => a.name.localeCompare(b.name, "en"));
}

function licenceFilesOf({ manifest_path }) {
  const directory = path.dirname(manifest_path);
  return [directory, path.join(directory, "openssl")]
    .filter(existsSync)
    .flatMap((at) =>
      readdirSync(at, { withFileTypes: true })
        .filter((entry) => entry.isFile() && LICENCE_FILE.test(entry.name))
        .map((entry) => path.join(at, entry.name)),
    );
}

export function licensesOf(triple) {
  const texts = new Map();
  const add = (owner, file) => {
    const text = textOf(file);
    // The same licence, however its lines are wrapped
    const key = text.replace(/\s+/g, " ");
    if (!texts.has(key)) texts.set(key, { text, owners: new Set() });
    texts.get(key).owners.add(owner);
  };

  const crates = linkedCrates(triple);
  for (const crate of crates)
    for (const file of licenceFilesOf(crate))
      add(`${crate.name} ${crate.version}`, file);
  add("Typst", path.join(import.meta.dirname, "legal/typst-NOTICE"));
  if (triple.includes("musl"))
    add("musl", path.join(import.meta.dirname, "legal/musl-COPYRIGHT"));

  const list = crates.map(
    ({ name, version, license }) =>
      `${name} ${version}: ${license}, https://crates.io/crates/${name}/${version}`,
  );
  const others = [
    "the Rust standard library: MIT OR Apache-2.0, https://github.com/rust-lang/rust",
    ...(triple.includes("musl")
      ? [
          "musl: MIT, https://musl.libc.org",
          "OpenSSL: Apache-2.0, https://openssl.org",
        ]
      : []),
  ];
  return [
    `typscope\n\n${textOf(path.join(ROOT, "LICENSE"))}`,
    `This program also contains the following. Their source is at the links, and
the texts of their licences are below.

${[...others, ...list].join("\n")}`,
    ...[...texts.values()].map(
      ({ text, owners }) => `${[...owners].join(", ")}\n\n${text}`,
    ),
  ].join(`\n\n${RULE}\n\n`);
}
