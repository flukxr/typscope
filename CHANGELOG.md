# Changelog

Versions follow [SemVer](https://semver.org). The Typst release a version embeds
and the version of the output format are told by `typscope --version`.

## [0.1.0] - 2026-12-31

First published version. Embeds Typst 0.15.1; output format 1.

- The pages of a document as JSON: text, shapes, images and links with their
  positions, and the elements around them with their fields.
- The styles inside formulas, which Typst's own code does not tell.
- `--fonts-dir`, which writes out the fonts the text is set in.

[0.1.0]: https://github.com/flukxr/typscope/releases/tag/v0.1.0
