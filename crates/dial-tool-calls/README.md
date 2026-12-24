# dial-tool-calls

Read tool calls that language models write as plain text, and write tool catalogs and call history
in each model family's own text format.

Inference servers that don't parse a model's tool-call syntax (llama.cpp without a matching
template, MLX, many OpenAI-compatible proxies) return it as assistant text. This crate turns that
text back into structured calls for the forms open-weight models actually produce:

| Form | Example opener |
|---|---|
| Hermes / Qwen3 JSON | `<tool_call>{"name": …, "arguments": …}</tool_call>` |
| Qwen3-Coder XML | `<function=read><parameter=path>…` |
| GLM 4.5+ | `<tool_call>read<arg_key>path</arg_key><arg_value>…` |
| Mistral | `[TOOL_CALLS][…]` or `[TOOL_CALLS]name[ARGS]{…}` |
| Llama 3.x | `<|python_tag|>{…}` |
| DeepSeek V3/R1 | `<｜tool▁call▁begin｜>function<｜tool▁sep｜>name` |
| Kimi K2 | `<|tool_call_begin|>functions.name:0<|tool_call_argument_begin|>{…}` |
| gpt-oss harmony | `<|channel|>commentary to=functions.name<|message|>{…}<|call|>` |
| Pythonic (Llama 3.2/4) | `[read(path="a.rs")]` |
| Fenced JSON | ```` ```json {"name": …, "arguments": …} ``` ```` |

## Lenient recovery

```rust
use dial_tool_calls::extract;

let reply = "Checking.\n<tool_call>{\"name\": \"read\", \"arguments\": {\"path\": \"a.rs\"}}</tool_call>";
let (prose, calls) = extract(reply).unwrap();
assert_eq!(prose, "Checking.");
assert_eq!(calls[0].name, "read");

// An unreadable call is reported, not dropped or guessed:
let (_, calls) = extract("<tool_call>{\"name\": \"bash\", \"arguments\": {\"cmd\": </tool_call>").unwrap();
assert!(calls[0].malformed_arguments);
```

- `Hider` forwards streamed text but withholds call markup, so a UI never flashes raw syntax.
- `Healer` separates leaked `<think>` / `<thinking>` reasoning (and Inkling frames) from visible text,
  without rewriting tags inside tool-call arguments. `Healer::with_framing` adds one model's own
  reasoning markers (`ReasoningFraming`) at the start of a reply.
- `extract_trailing` reads calls that close a model's reasoning when it wrote no answer.

## Explicit dialects

When you know the model family, `ToolDialect` renders an OpenAI-shaped chat request into that
family's text protocol (tool catalog in the system prompt, prior calls and results replayed as the
model was trained to see them) and reads a reply back only when its *whole* text is a run of
complete calls to offered tools:

```rust
use dial_tool_calls::ToolDialect;
use serde_json::json;

let tools = [json!({"type": "function", "function": {
    "name": "read",
    "parameters": {"type": "object", "properties": {"path": {"type": "string"}}}
}})];
let mut body = json!({
    "messages": [{"role": "user", "content": "Open a.rs"}],
    "tools": tools,
});
ToolDialect::Qwen3.project(&mut body).unwrap();
assert_eq!(body["tools"], json!([]));
assert_eq!(body["messages"][0]["role"], "system"); // the tool catalog

let reply = "<tool_call>\n{\"name\": \"read\", \"arguments\": {\"path\": \"a.rs\"}}\n</tool_call>";
// `accepts` is your JSON Schema check for the arguments.
let calls = ToolDialect::Qwen3.parse_reply(reply, &tools, |_schema, _args| true).unwrap();
assert_eq!(calls[0].arguments, json!({"path": "a.rs"}));
assert!(ToolDialect::Qwen3.parse_reply("Sure, reading it now.", &tools, |_, _| true).is_none());
```

Dialects serialize with serde as `qwen3`, `qwen3-coder`, `mistral`, `llama-json`, `deep-seek`,
`kimi`, `inkling`, `harmony`, `glm`, `pythonic` and `fenced-json` (`ToolDialect::NAMES`).

Extracted from [Dial](https://github.com/KiidxAtlas/dial), which uses it for every local model
route. MIT licensed.
