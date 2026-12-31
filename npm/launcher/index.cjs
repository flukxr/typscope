// Fails while it loads, not when `adapterPath` is read, so that whoever
// requires the package learns at once that there is no program to run.
const { optionalDependencies, typst, version } = require("./package.json");

const target = `${process.platform}-${process.arch}`;
const name = `@flukxr/typscope-${target}`;
if (!(name in optionalDependencies)) {
  throw new Error(
    `typscope is not built for ${target}. With Rust it can be built by "cargo install typscope --locked".`,
  );
}

let adapterPath;
try {
  adapterPath = require.resolve(
    `${name}/typscope${process.platform === "win32" ? ".exe" : ""}`,
  );
} catch (cause) {
  throw new Error(
    `${name} is missing. Install @flukxr/typscope again, with optional dependencies.`,
    { cause },
  );
}

module.exports = { adapterPath, typstVersion: typst.version, version };
