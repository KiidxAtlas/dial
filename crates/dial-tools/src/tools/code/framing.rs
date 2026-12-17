//! Bounded Content-Length framing for language servers and debug adapters.
use serde_json::Value;
use std::io::{self, BufRead, Read};

pub(super) const DAP_MAX_FRAME: usize = 8 * 1024 * 1024;
const DAP_MAX_HEADER: usize = 8 * 1024;
pub(super) const LSP_MAX_HEADER_LINE: usize = 4096;
pub(super) const LSP_MAX_HEADERS: usize = 32;
const LSP_MAX_MESSAGE: usize = 64 * 1024 * 1024;

pub(super) fn header(length: usize) -> String {
    format!("Content-Length: {length}\r\n\r\n")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Protocol {
    Lsp,
    Dap,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

use Protocol::{Dap, Lsp};

impl Protocol {
    fn read_error(self, part: &str, error: io::Error) -> io::Error {
        match self {
            Lsp => error,
            Dap => invalid(format!("reading DAP {part}: {error}")),
        }
    }

    fn parse_header(self, text: &str, count: usize, length: &mut Option<usize>) -> io::Result<()> {
        let (name, value) = match self {
            Lsp => {
                if count >= LSP_MAX_HEADERS {
                    return Err(invalid("too many headers"));
                }
                let text = text.strip_suffix('\r').unwrap_or(text);
                let (name, value) = text
                    .split_once(':')
                    .ok_or_else(|| invalid(format!("malformed header {text:?}")))?;
                (name.trim(), value)
            }
            Dap => {
                let Some(pair) = text.trim().split_once(':') else {
                    return Ok(());
                };
                pair
            }
        };
        if name.eq_ignore_ascii_case("content-length") {
            if self == Dap && length.is_some() {
                return Err(invalid("duplicate DAP Content-Length"));
            }
            let value = value.trim();
            *length = Some(value.parse().map_err(|_| match self {
                Lsp => invalid(format!("bad Content-Length {value:?}")),
                Dap => invalid("invalid DAP Content-Length"),
            })?);
        }
        Ok(())
    }
}

/// Clean EOF is only valid between messages. A framing error ends the stream.
pub(super) fn read_message(
    reader: &mut impl BufRead,
    protocol: Protocol,
) -> io::Result<Option<Value>> {
    let mut length = None;
    let mut total = 0;
    let mut line = Vec::new();
    for count in 0.. {
        // DAP caps the entire header including the separator; LSP caps each line excluding LF.
        let limit = match protocol {
            Dap => DAP_MAX_HEADER - total,
            Lsp => LSP_MAX_HEADER_LINE,
        };
        line.clear();
        let read = reader
            .take(limit as u64 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|e| protocol.read_error("header", e))?;
        if read == 0 && count == 0 {
            return Ok(None);
        }
        total += read;
        if protocol == Dap && read > limit {
            return Err(invalid("DAP header exceeds limit"));
        }
        if line.pop() != Some(b'\n') {
            let message = match protocol {
                Dap => "truncated DAP header",
                Lsp if read > limit => return Err(invalid("header line too long")),
                Lsp if read == 0 => "stream ended inside the headers",
                Lsp => "stream ended inside a header",
            };
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, message));
        }
        if line == b"\r" || (protocol == Lsp && line.is_empty()) {
            break;
        }
        let text = std::str::from_utf8(&line).map_err(|_| match protocol {
            Dap => invalid("DAP header is not UTF-8"),
            Lsp => invalid("header is not valid UTF-8"),
        })?;
        protocol.parse_header(text, count, &mut length)?;
    }
    let length = length.ok_or_else(|| match protocol {
        Dap => invalid("DAP frame has no Content-Length"),
        Lsp => invalid("missing Content-Length header"),
    })?;
    match protocol {
        Dap if length > DAP_MAX_FRAME => return Err(invalid("DAP frame exceeds limit")),
        Lsp if length > LSP_MAX_MESSAGE => {
            return Err(invalid(format!(
                "message of {length} bytes exceeds the {LSP_MAX_MESSAGE} byte limit"
            )));
        }
        _ => {}
    }
    // Do not allocate the advertised size up front for a short or stalled peer.
    let mut body = Vec::new();
    reader
        .take(length as u64)
        .read_to_end(&mut body)
        .map_err(|e| protocol.read_error("body", e))?;
    if body.len() != length {
        let message = match protocol {
            Dap => "reading DAP body: failed to fill whole buffer",
            Lsp => "stream ended inside a message body",
        };
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, message));
    }
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|e| match protocol {
            Dap => invalid(format!("invalid DAP JSON: {e}")),
            Lsp => invalid(format!("body is not JSON: {e}")),
        })
}
