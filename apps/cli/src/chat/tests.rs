use super::*;
use std::io::{self, Read};
use std::sync::mpsc;

const SHORT: Duration = Duration::from_secs(5);

/// Reader that stays open until the test drops its sender, like a pipe whose writer never exits.
struct OpenPipe(mpsc::Receiver<()>);

impl Read for OpenPipe {
    fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
        let _ = self.0.recv();
        Ok(0)
    }
}

/// Reader that never reaches end-of-file and keeps producing bytes.
struct Endless;

impl Read for Endless {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        buf.fill(b'x');
        Ok(buf.len())
    }
}

struct Broken;

impl Read for Broken {
    fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("pipe broke"))
    }
}

#[test]
fn bounded_read_accepts_up_to_the_limit_and_refuses_one_byte_more() {
    let cases = [(0, 16, true), (16, 16, true), (17, 16, false)];
    for (len, limit, accepted) in cases {
        let input = vec![b'a'; len];
        let result = read_bounded(io::Cursor::new(input.clone()), "piped stdin", limit, SHORT);
        match (accepted, result) {
            (true, Ok(bytes)) => assert_eq!(bytes, input, "len {len} limit {limit}"),
            (false, Err(error)) => assert!(
                format!("{error:#}").contains("piped stdin exceeds the"),
                "len {len} limit {limit}: {error:#}"
            ),
            (expected, other) => {
                panic!("len {len} limit {limit}: expected accepted={expected}, got {other:?}")
            }
        }
    }
}

#[test]
fn endless_producer_is_refused_without_reading_past_the_limit() {
    let error = read_bounded(Endless, "piped stdin", 1024, SHORT).unwrap_err();
    assert!(format!("{error:#}").contains("exceeds the"), "{error:#}");
}

#[test]
fn pipe_that_never_closes_fails_at_the_deadline() {
    let (release, gate) = mpsc::channel::<()>();
    let started = std::time::Instant::now();
    let error = read_bounded(
        OpenPipe(gate),
        "piped stdin",
        1024,
        Duration::from_millis(50),
    )
    .unwrap_err();
    drop(release);
    assert!(started.elapsed() < SHORT, "deadline was not enforced");
    let text = format!("{error:#}");
    assert!(text.contains("did not reach end-of-file within"), "{text}");
    // Stdin is read whenever it is not a terminal, prompt argument or not, so the advice has to
    // be about stdin itself.
    assert!(text.contains("</dev/null"), "{text}");
}

#[test]
fn read_errors_keep_their_cause() {
    let error = read_bounded(Broken, "piped stdin", 1024, SHORT).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("reading piped stdin"), "{text}");
    assert!(text.contains("pipe broke"), "{text}");
}
