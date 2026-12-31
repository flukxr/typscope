// Installs the packages in npm/dist for this platform into an empty project
// and uses them as people do.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import path from "node:path";

const HERE = import.meta.dirname;
const version = /^version = "(.+)"$/m.exec(
  readFileSync(path.join(HERE, "../Cargo.toml"), "utf8"),
)[1];
const directory = mkdtempSync(path.join(tmpdir(), "typscope-check-"));
const npm = (...args) =>
  execFileSync("npm", args, {
    cwd: directory,
    encoding: "utf8",
    shell: process.platform === "win32",
  });

try {
  writeFileSync(path.join(directory, "package.json"), '{ "private": true }\n');
  writeFileSync(path.join(directory, "a.typ"), "= Title\n");
  const packed = [`-${process.platform}-${process.arch}`, ""].map(
    (suffix) =>
      `"${path.join(HERE, "dist", `flukxr-typscope${suffix}-${version}.tgz`)}"`,
  );
  // The packages of the other platforms are not published yet
  const files =
    process.platform === "win32"
      ? packed
      : packed.map((file) => file.slice(1, -1));
  npm("install", "--no-audit", "--no-fund", "--omit=optional", ...files);

  const {
    adapterPath,
    typstVersion,
    version: reported,
  } = createRequire(path.join(directory, "index.js"))("@flukxr/typscope");
  assert.equal(reported, version);
  const about = JSON.parse(
    execFileSync(adapterPath, ["--version"], { encoding: "utf8" }),
  );
  assert.deepEqual(about, { adapter: version, format: 1, typst: typstVersion });

  const { pages } = JSON.parse(
    npm("exec", "--offline", "--", "typscope", "a.typ"),
  );
  assert.equal(pages.length, 1);
  assert.equal(pages[0].items.find(({ t }) => t === "text").text, "Title");
  console.log(
    `@flukxr/typscope ${version} works on ${process.platform}-${process.arch}`,
  );
} finally {
  rmSync(directory, { recursive: true, force: true });
}
