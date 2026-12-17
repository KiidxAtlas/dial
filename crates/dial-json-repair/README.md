# dial-json-repair

Parse the near-valid JSON that language models write into tool-call arguments.

A model that writes a whole file into `{"content": "..."}` often leaves a raw newline inside the string,
writes `\d` in a regex, or quotes with `'`. Strict JSON rejects all of those and the model has to generate the
whole payload again. Every repair here changes only how the text is *spelled*, never what it says:

- raw control characters inside strings are kept as themselves;
- an invalid escape (`\d`, `\s`) keeps its backslash;
- single-quoted strings, unquoted keys and trailing commas are accepted;
- a JSON object that was itself encoded as a JSON string is unwrapped once (`parse_arguments`).

Input that is cut off (unterminated string, missing brace) or has trailing text is refused: running a
half-written call is worse than asking for it again.

```rust
use dial_json_repair::{parse, parse_arguments};

let args = parse_arguments(r#"{path: 'a.rs', pattern: '\d+', }"#).unwrap();
assert_eq!(args["pattern"], r"\d+");
assert!(parse(r#"{"content": "cut off"#).is_err());
```

Strict JSON is tried first, so valid input costs a single `serde_json` parse.

Extracted from [Dial](https://github.com/KiidxAtlas/dial), which uses it for every model provider. MIT licensed.
