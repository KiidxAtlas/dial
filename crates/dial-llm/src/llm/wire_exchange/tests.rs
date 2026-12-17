use super::*;
use std::collections::VecDeque;

struct MockCodec {
    frames: VecDeque<String>,
}

impl WireCodec for MockCodec {
    type Stream = VecDeque<String>;
    type State = String;

    fn send(&mut self) -> Result<Self::Stream> {
        Ok(std::mem::take(&mut self.frames))
    }

    fn init_state(&self) -> Self::State {
        String::new()
    }

    fn next_frame(
        &mut self,
        stream: &mut Self::Stream,
        state: &mut Self::State,
        on_text: &mut Option<&mut dyn FnMut(&str) -> bool>,
        _on_event: &mut dyn FnMut(&StreamEvent) -> bool,
    ) -> Result<FrameOutcome> {
        let Some(chunk) = stream.pop_front() else {
            return Ok(FrameOutcome::Done);
        };
        if let Some(cb) = on_text.as_mut()
            && !cb(&chunk)
        {
            return Ok(FrameOutcome::Stop);
        }
        state.push_str(&chunk);
        Ok(FrameOutcome::Continue)
    }

    fn finish(self, state: Self::State) -> Result<Reply> {
        Ok(Reply {
            text: state,
            ..Reply::default()
        })
    }
}

#[test]
fn run_exchange_accumulates_frames_and_respects_interrupt() {
    let cancel = AtomicBool::new(false);
    let mut seen = String::new();
    let mut cb = |chunk: &str| {
        seen.push_str(chunk);
        true
    };
    let mut on_text: Option<&mut dyn FnMut(&str) -> bool> = Some(&mut cb);
    let reply = run_exchange(
        MockCodec {
            frames: VecDeque::from(["hello ".to_owned(), "world".to_owned()]),
        },
        &cancel,
        &mut on_text,
        &mut |_| true,
    )
    .expect("exchange");
    assert_eq!(reply.text, "hello world");
    assert_eq!(seen, "hello world");

    cancel.store(true, Ordering::SeqCst);
    let err = run_exchange(
        MockCodec {
            frames: VecDeque::from(["ignored".to_owned()]),
        },
        &cancel,
        &mut None,
        &mut |_| true,
    )
    .expect_err("cancelled");
    assert!(err.downcast_ref::<Interrupted>().is_some());
}
