# brush-parser 0.4.0 (patched for Dial)

Upstream: https://github.com/reubeno/brush, MIT licensed (`LICENSE`), revision in
`.cargo_vcs_info.json`. Extracted from the crates.io archive, SHA-256
`9f64b19efc02f0dd6cac1d462e20a1098f425f09cb13624efbb1b7d63f061735` verified
against Dial's pre-patch `Cargo.lock`. Omitted the crate's own lockfile; kept
`Cargo.toml.orig` as published. Dial selects this copy via `[patch.crates-io]`.

- `Cargo.toml` keeps `insta` only for upstream snapshot tests.
- `src/parse_cache.rs` replaces `cached` macros with the existing `lru` crate.
  Arithmetic, word and token parsing each keep their own 64-entry process-wide
  cache of successful results. Keys retain the input and all applicable options.
  The matching `brush-core` patch shares this helper for programs and prompts.

Drop the patch when compatible upstream releases remove these production
requirements. Remove the sibling path and helper references in `brush-core`
at the same time. The upstream `brush-builtins` version used by Dial needs 0.4.
