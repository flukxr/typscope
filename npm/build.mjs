// Packs the npm packages into npm/dist:
//   node npm/build.mjs <target> <program>   the program for one platform
//   node npm/build.mjs launcher             the package people install
import { execFileSync } from "node:child_process";
import {
  chmodSync,
  cpSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import path from "node:path";
import { licensesOf } from "./licenses.mjs";

const HERE = import.meta.dirname;
const ROOT = path.join(HERE, "..");
const DIST = path.join(HERE, "dist");
const REPOSITORY = "https://github.com/flukxr/typscope";

/** Rust's names of the platforms, by Node's. */
const TARGETS = {
  "darwin-arm64": "aarch64-apple-darwin",
  "darwin-x64": "x86_64-apple-darwin",
  "linux-arm64": "aarch64-unknown-linux-musl",
  "linux-x64": "x86_64-unknown-linux-musl",
  "win32-arm64": "aarch64-pc-windows-msvc",
  "win32-x64": "x86_64-pc-windows-msvc",
};

const read = (file) => readFileSync(path.join(ROOT, file), "utf8");
const version = /^version = "(.+)"$/m.exec(read("Cargo.toml"))[1];
const typstVersion = /name = "typst"\r?\nversion = "(.+)"/.exec(
  read("Cargo.lock"),
)[1];

const manifestOf = (name, description, fields) => ({
  name,
  version,
  description,
  ...fields,
  author: "flukxr",
  repository: { type: "git", url: `git+${REPOSITORY}.git` },
  homepage: `${REPOSITORY}#readme`,
  bugs: `${REPOSITORY}/issues`,
  publishConfig: { access: "public" },
});

/** Packs a directory with `files`, from their contents. */
function pack(manifest, fill) {
  const directory = path.join(HERE, "work", manifest.name.split("/")[1]);
  rmSync(directory, { recursive: true, force: true });
  mkdirSync(directory, { recursive: true });
  mkdirSync(DIST, { recursive: true });
  fill(directory);
  writeFileSync(
    path.join(directory, "package.json"),
    JSON.stringify(manifest, null, 2) + "\n",
  );
  execFileSync("npm", ["pack", "--pack-destination", DIST], {
    cwd: directory,
    // npm is a script on Windows; nothing here comes from outside
    shell: process.platform === "win32",
    stdio: ["ignore", "ignore", "inherit"],
  });
}

function platform(target, program) {
  const [os, cpu] = target.split("-");
  const file = os === "win32" ? "typscope.exe" : "typscope";
  const name = `@flukxr/typscope-${target}`;
  pack(
    manifestOf(name, `typscope for ${target}`, {
      license: "SEE LICENSE IN LICENSES.txt",
      os: [os],
      cpu: [cpu],
    }),
    (directory) => {
      cpSync(program, path.join(directory, file));
      chmodSync(path.join(directory, file), 0o755);
      writeFileSync(
        path.join(directory, "LICENSES.txt"),
        licensesOf(TARGETS[target]) + "\n",
      );
      writeFileSync(
        path.join(directory, "README.md"),
        `# ${name}\n\nThe program of [typscope](${REPOSITORY}) for ${target}. Install \`@flukxr/typscope\`\ninstead: it brings the package for the platform at hand.\n`,
      );
    },
  );
}

function launcher() {
  pack(
    manifestOf(
      "@flukxr/typscope",
      "Prints where Typst put everything on the page, as JSON",
      {
        keywords: ["typst", "layout", "json", "typesetting"],
        license: "MIT",
        bin: { typscope: "bin.cjs" },
        exports: { ".": { types: "./index.d.cts", default: "./index.cjs" } },
        engines: { node: ">=20" },
        typst: { version: typstVersion },
        optionalDependencies: Object.fromEntries(
          Object.keys(TARGETS).map((target) => [
            `@flukxr/typscope-${target}`,
            version,
          ]),
        ),
      },
    ),
    (directory) => {
      cpSync(path.join(HERE, "launcher"), directory, { recursive: true });
      for (const file of ["LICENSE", "README.md", "FORMAT.md"])
        cpSync(path.join(ROOT, file), path.join(directory, file));
    },
  );
}

const [target, program] = process.argv.slice(2);
if (target === "launcher") launcher();
else if (target in TARGETS && program) platform(target, path.resolve(program));
else
  throw new Error(
    `Usage: build.mjs launcher | <${Object.keys(TARGETS).join("|")}> <program>`,
  );
