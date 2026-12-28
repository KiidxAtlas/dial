use super::*;

fn parsed(path: &str, text: &str) -> Parsed {
    parse(Path::new(path), text).unwrap()
}

fn listed(parsed: &Parsed) -> Vec<(String, &'static str, usize, usize)> {
    parsed
        .symbols
        .iter()
        .map(|s| (s.qualified(), s.kind.label(), s.start, s.end))
        .collect()
}

#[test]
fn declarations_reached_without_their_name_are_marked_implicit() {
    for (path, text, expected) in [
        (
            "a.rs",
            "#[test]\nfn checks() {}\n#[inline]\n/// Doc.\nfn helper() {}\n#[tauri::command]\nfn invoked() {}\nstruct Queue;\nimpl Queue { fn push(&self) {} }\nimpl Drop for Queue { fn drop(&mut self) {} }\nfn main() {}\n",
            vec!["checks", "invoked", "Queue::drop", "main"],
        ),
        (
            "gated.rs",
            "#[cfg(test)]\nfn fixture() {}\n#[cfg(any(test, feature = \"kit\"))]\nmod kit {\n    pub fn nested() {}\n}\n#[cfg(not(test))]\nfn real() {}\n#[cfg(feature = \"test\")]\nfn featured() {}\n#[cfg(unix)]\nfn platform() {}\n",
            vec!["fixture", "nested"],
        ),
        (
            "a.py",
            "@app.route('/')\ndef index():\n    pass\n\nclass Plain:\n    def __len__(self):\n        pass\n    @property\n    def size(self):\n        pass\n\nclass Child(Plain):\n    def hook(self):\n        pass\n",
            vec!["index", "Plain::__len__", "Child::hook"],
        ),
        (
            "a.ts",
            "export default function page() {}\nfunction local() {}\nclass Plain { run() {} }\nclass Child extends Plain { render() {} }\nconst handler = { onOpen() {} };\n",
            vec!["page", "Child::render", "onOpen"],
        ),
        (
            "a.go",
            "package a\n\ntype Queue struct{}\n\nfunc (q Queue) String() string { return \"\" }\n",
            vec!["Queue::String"],
        ),
    ] {
        let implicit: Vec<String> = parsed(path, text)
            .symbols
            .iter()
            .filter(|symbol| symbol.implicit)
            .map(Symbol::qualified)
            .collect();
        assert_eq!(implicit, expected, "{path}");
    }
}

#[test]
fn names_inside_attribute_and_format_strings_are_uses_but_prose_is_not() {
    let found = parsed(
        "a.rs",
        "struct Limits {\n    #[serde(default = \"presets::small\")]\n    size: u32,\n    #[doc = \"mentions unrelated words\"]\n    other: u32,\n}\nfn show() {\n    println!(\"{NOTE} {count:>4} {{escaped}} plain\");\n}\n",
    );
    assert_eq!(found.uses["small"], [2]);
    assert_eq!(found.uses["presets"], [2]);
    assert_eq!(found.uses["NOTE"], [8]);
    assert_eq!(found.uses["count"], [8]);
    for absent in ["unrelated", "plain"] {
        assert!(!found.uses.contains_key(absent), "{absent}");
    }
}

#[test]
fn declarations_carry_owner_kind_and_lines_in_each_language() {
    for (path, text, expected) in [
        (
            "a.rs",
            "const LIMIT: usize = 1;\nstruct Queue<T>(T);\nimpl<T> Queue<T> {\n    fn push(&self) {\n    }\n}\ntrait Sink {\n    fn accept(&self);\n}\n",
            vec![
                ("LIMIT", "constant", 1, 1),
                ("Queue", "type", 2, 2),
                ("Queue::push", "function", 4, 5),
                ("Sink", "type", 7, 9),
                ("Sink::accept", "function", 8, 8),
            ],
        ),
        (
            "a.py",
            "class Queue:\n    def push(self):\n        pass\n\ndef drain():\n    pass\n",
            vec![
                ("Queue", "type", 1, 3),
                ("Queue::push", "function", 2, 3),
                ("drain", "function", 5, 6),
            ],
        ),
        (
            "a.ts",
            "export const drain = (a: number) => {\n  const local = a;\n  return local;\n};\nexport interface Sink { accept(): void }\nclass Queue {\n  push() {}\n}\n",
            vec![
                ("drain", "function", 1, 4),
                ("Sink", "type", 5, 5),
                ("Sink::accept", "function", 5, 5),
                ("Queue", "type", 6, 8),
                ("Queue::push", "function", 7, 7),
            ],
        ),
        (
            "a.go",
            "package a\n\ntype Queue struct{}\n\nfunc (q *Queue) Push() {\n}\n\nfunc Drain() {}\n",
            vec![
                ("Queue", "type", 3, 3),
                ("Queue::Push", "function", 5, 6),
                ("Drain", "function", 8, 8),
            ],
        ),
        (
            "a.cpp",
            "struct Queue { int size; };\nint *drain(struct Queue q) {\n  return 0;\n}\nvoid Queue::push() {}\n",
            vec![
                ("Queue", "type", 1, 1),
                ("drain", "function", 2, 4),
                ("Queue::push", "function", 5, 5),
            ],
        ),
        (
            "A.java",
            "class Queue {\n  void push() {}\n}\n",
            vec![("Queue", "type", 1, 3), ("Queue::push", "function", 2, 2)],
        ),
        (
            "a.rb",
            "class Queue\n  def push\n  end\nend\n",
            vec![("Queue", "type", 1, 4), ("Queue::push", "function", 2, 3)],
        ),
        (
            "a.swift",
            "class Queue {\n  func push() {}\n}\n",
            vec![("Queue", "type", 1, 3), ("Queue::push", "function", 2, 2)],
        ),
        (
            "a.kt",
            "class Queue {\n  fun push() {}\n}\n",
            vec![("Queue", "type", 1, 3), ("Queue::push", "function", 2, 2)],
        ),
        (
            "a.php",
            "<?php\nclass Queue {\n  function push() {}\n}\n",
            vec![("Queue", "type", 2, 4), ("Queue::push", "function", 3, 3)],
        ),
        (
            "a.cs",
            "class Queue {\n  void Push() {}\n}\n",
            vec![("Queue", "type", 1, 3), ("Queue::Push", "function", 2, 2)],
        ),
    ] {
        let expected: Vec<_> = expected
            .into_iter()
            .map(|(name, kind, start, end)| (name.to_owned(), kind, start, end))
            .collect();
        assert_eq!(listed(&parsed(path, text)), expected, "{path}");
    }
}

#[test]
fn uses_are_code_references_not_comments_strings_or_the_declaration_itself() {
    let found = parsed(
        "a.rs",
        "/// route is prose\nfn route() {}\nfn main() {\n    let text = \"route\";\n    // route\n    route();\n    println!(\"{}\", route());\n}\n",
    );
    assert_eq!(found.uses.get("route"), Some(&vec![6, 7]));
}

#[test]
fn documentation_comes_from_comments_above_or_a_docstring() {
    let rust = parsed(
        "a.rs",
        "/// Waits longer\n/// after each failure.\n#[inline]\nfn backoff() {}\n",
    );
    assert_eq!(rust.symbols[0].doc, "Waits longer after each failure.");
    let python = parsed("a.py", "def backoff():\n    \"\"\"Waits longer.\"\"\"\n");
    assert_eq!(python.symbols[0].doc, "Waits longer.");
}

#[test]
fn changes_name_only_declarations_whose_own_code_differs() {
    let before = "struct Queue { size: usize }\nimpl Queue {\n    fn push(&self) { one(); }\n    fn pop(&self) { two(); }\n}\nfn gone() {}\nfn same() { three(); }\n";
    let after = "struct Queue { size: usize }\nimpl Queue {\n    fn push(&self, item: u8) { one(); }\n    fn pop(&self) { other(); }\n}\n// moved and commented\nfn same() {\n    // explained\n    three();\n}\nfn added() {}\n";
    let found: Vec<_> = changes(&parsed("a.rs", before), &parsed("a.rs", after))
        .into_iter()
        .map(|(change, symbol)| (change, symbol.qualified()))
        .collect();
    assert_eq!(
        found,
        [
            (Change::Removed, "gone".to_owned()),
            (Change::Signature, "Queue::push".to_owned()),
            (Change::Body, "Queue::pop".to_owned()),
        ]
    );
}

#[test]
fn a_type_changes_with_its_fields_but_not_with_its_methods() {
    let class = |field: &str, body: &str| {
        parsed(
            "a.py",
            &format!("class Queue:\n    size = {field}\n    def push(self):\n        {body}\n"),
        )
    };
    let names = |before: &Parsed, after: &Parsed| -> Vec<String> {
        changes(before, after)
            .iter()
            .map(|(_, symbol)| symbol.qualified())
            .collect()
    };
    let before = class("1", "one()");
    assert_eq!(names(&before, &class("1", "two()")), ["Queue::push"]);
    assert_eq!(names(&before, &class("2", "one()")), ["Queue"]);
    // Python indentation alone changes behavior.
    let nested = |indent: &str| {
        parsed(
            "a.py",
            &format!("def f():\n  if a:\n    b()\n{indent}c()\n"),
        )
    };
    assert_eq!(names(&nested("  "), &nested("    ")), ["f"]);
}

#[test]
fn unsupported_and_minified_sources_yield_no_symbols() {
    assert!(parse(Path::new("a.md"), "# route\n").is_none());
    let minified = "function a(){return 1};".repeat(100);
    assert!(parsed("a.js", &minified).symbols.is_empty());
}
