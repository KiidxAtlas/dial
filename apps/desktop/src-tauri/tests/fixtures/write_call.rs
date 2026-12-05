use serde_json::{Value, json};

pub(crate) fn write_call(id: &str, path: &str, content: &str) -> Value {
    json!({"role":"assistant","tool_calls":[{"index":0,"id":id,"type":"function","function":{
        "name":"write","arguments":json!({"path":path,"content":content}).to_string()
    }}]})
}
