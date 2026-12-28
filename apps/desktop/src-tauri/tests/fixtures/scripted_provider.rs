use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::mpsc,
    time::Duration,
};

const WAIT: Duration = Duration::from_secs(30);

fn line_is_metadata(line: &str) -> bool {
    line.starts_with("GET ") || line.starts_with("POST /api/show ")
}

pub(crate) fn scripted_provider(
    listener: TcpListener,
    replies: impl IntoIterator<Item = Value>,
    stall: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
    expected_first_prompt: Option<&str>,
    mut observe: impl FnMut(&Value),
) {
    let mut replies = replies.into_iter().peekable();
    let mut stall = stall;
    let mut expected_first_prompt = expected_first_prompt;
    loop {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        stream.set_write_timeout(Some(WAIT)).unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut request_line = String::new();
        if reader.read_line(&mut request_line).unwrap() == 0 {
            continue;
        }
        let mut line = String::new();
        let mut length = None;
        loop {
            line.clear();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = Some(value.trim().parse::<usize>().unwrap());
            }
        }
        let mut body = vec![0; length.unwrap_or(0)];
        reader.read_exact(&mut body).unwrap();
        if line_is_metadata(&request_line) {
            write!(
                stream,
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            continue;
        }
        assert!(
            request_line.starts_with("POST /v1/chat/completions "),
            "{request_line}"
        );
        let request: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(request["model"], "scripted");
        observe(&request);
        if let Some(prompt) = expected_first_prompt.take() {
            let latest = request["messages"]
                .as_array()
                .unwrap()
                .iter()
                .rev()
                .filter(|message| message["role"] == "user")
                .map(|message| &message["content"])
                // The backend may append these engine notices as synthetic user messages.
                .find(|content| {
                    !content.as_str().is_some_and(|text| {
                        (text.starts_with("<dial-notice kind=\"runtime_limits\">\n")
                            || text.starts_with("<dial-notice kind=\"session_mode\">\n"))
                            && text.ends_with("\n</dial-notice>")
                    })
                })
                .unwrap();
            assert_eq!(latest, prompt, "unexpected inference (possibly a replay)");
        }
        let Some(delta) = replies.next() else {
            let (started, released) = stall
                .take()
                .expect("unexpected inference after scripted responses");
            assert_eq!(request["stream"], true);
            // Leave the response unfinished until Desktop receives the interrupted turn.
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").unwrap();
            started.send(()).unwrap();
            released.recv_timeout(WAIT).unwrap();
            return;
        };
        // A refusal the engine must report instead of retrying by itself.
        if let Some(message) = delta["refuse"].as_str() {
            let body =
                json!({"error":{"message":message,"type":"invalid_request_error"}}).to_string();
            write!(stream, "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            continue;
        }
        // An array streams one piece at a time, slowly enough for the app to show each.
        if let Some(pieces) = delta.as_array() {
            assert_eq!(request["stream"], true);
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").unwrap();
            for piece in pieces {
                let chunk =
                    json!({"choices":[{"index":0,"delta":{"content":piece},"finish_reason":null}]});
                write!(stream, "data: {chunk}\n\n").unwrap();
                stream.flush().unwrap();
                std::thread::sleep(Duration::from_millis(40));
            }
            let end = json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
            write!(stream, "data: {end}\n\ndata: [DONE]\n\n").unwrap();
            if stall.is_none() && replies.peek().is_none() {
                return;
            }
            continue;
        }
        let finish = if delta.get("tool_calls").is_some() {
            "tool_calls"
        } else {
            "stop"
        };
        let (kind, body) = if request["stream"] == true {
            (
                "text/event-stream",
                format!(
                    "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                    json!({"choices":[{"index":0,"delta":delta,"finish_reason":null}]}),
                    json!({"choices":[{"index":0,"delta":{},"finish_reason":finish}]})
                ),
            )
        } else {
            (
                "application/json",
                json!({"choices":[{"message":delta,"finish_reason":finish}]}).to_string(),
            )
        };
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        if stall.is_none() && replies.peek().is_none() {
            return;
        }
    }
}
