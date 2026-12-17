# dial-hashline

Line-anchored reads and patch-style edits for LLM coding tools.

Models are bad at reproducing exact old text for search-and-replace edits and worse at counting
lines in a file that has since changed. Hashline gives each read a short content tag and has the
model address lines by number *in that tagged snapshot*:

```text
[src/main.rs#3FA9]
1:fn main() {
2:    let a = 1;
3:}
```

A patch names the snapshot it was written against, so an edit to a file that changed since the
read is refused (or, in a tool that keeps snapshots, rebased with a line diff) instead of being
applied at the wrong lines:

```text
[src/main.rs#3FA9]
PUT 2.=2:
+    let a = 2;
PUT >2:
+    println!("{a}");
```

| Operation | Meaning |
|---|---|
| `PUT N.=M:` + `+` rows | replace lines N..=M (`N.=N` for one line) |
| `PUT <N:` / `PUT >N:` / `PUT >$:` | insert before N / after N / at the end |
| `PUT N*:` / `PUT >N*:` | replace the block (brace, indent or Markdown section) starting at N / insert after it |
| `CUT N.=M` / `CUT N*`, optionally `@name` | delete, keeping the lines in a register |
| `PUT >N @name` | paste a register |
| `REM` / `MV new/path` | delete / rename the file (left to the caller) |

Every `+` row is literal final content; `+` alone is a blank line. Line numbers always refer to the
tagged snapshot, never to earlier operations in the same patch, and operations may not overlap.

## Usage

```rust
let text = "fn main() {\n    let a = 1;\n}\n";
let tag = dial_hashline::tag_of(text);
assert!(dial_hashline::render("src/main.rs", text).starts_with(&format!("[src/main.rs#{tag}]\n1:fn main() {{")));

let patch = format!("[src/main.rs#{tag}]\nPUT 2.=2:\n+    let a = 2;\nPUT >2:\n+    println!(\"{{a}}\");\n");
let sections = dial_hashline::parse(&patch).unwrap();
let mut registers = dial_hashline::Registers::default();
let edited = dial_hashline::apply(&sections[0], text, &mut registers).unwrap();
assert_eq!(edited, "fn main() {\n    let a = 2;\n    println!(\"{a}\");\n}\n");

// The file changed since that read: the stale tag is refused.
assert!(dial_hashline::apply(&sections[0], &edited, &mut registers).is_err());
```

Tools that enforce their own policy can use the layers directly: `parse_patch`, `resolve_anchor`
with your own `AnchorTarget` (for example to refuse anchors on lines the model was never shown, as
Dial does with `Seen`), `apply_edits`, and `line_map` + `translate` to rebase an edit written
against an old snapshot onto the current text when every anchor sits on unchanged lines.

Extracted from [Dial](https://github.com/KiidxAtlas/dial), where it backs the `read` and `edit`
tools. MIT licensed.
