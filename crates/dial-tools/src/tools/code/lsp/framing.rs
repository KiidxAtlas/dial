//! LSP transport over the shared Content-Length codec.
use super::super::framing::{self, Protocol};
use serde_json::Value;
use std::io::{self, BufRead, Write};

pub fn read_message(reader: &mut impl BufRead) -> io::Result<Option<Value>> {
    framing::read_message(reader, Protocol::Lsp)
}

/// Write one framed message as a single `write_all`, then flush.
pub fn write_message(writer: &mut (impl Write + ?Sized), message: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(message)?;
    let mut frame = framing::header(body.len()).into_bytes();
    frame.extend_from_slice(&body);
    writer.write_all(&frame)?;
    writer.flush()
}

#[cfg(test)]
mod tests;
