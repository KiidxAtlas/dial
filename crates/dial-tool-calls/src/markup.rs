//! Streaming separation of leaked reasoning tags (`<think>`, `<thinking>`, Inkling frames) from
//! visible answer text.
use super::text_tool_calls::inkling;

#[derive(Clone, Copy, Default)]
enum Channel {
    #[default]
    FrameStart,
    Text,
    Think,
    InklingText,
    InklingThinking,
    ToolPayload,
}

const FRAME_HEADERS: &[(&str, Channel)] = &[
    (
        "<|message_model|><|content_thinking|>",
        Channel::InklingThinking,
    ),
    ("<|message_model|><|content_text|>", Channel::InklingText),
];

/// Streaming-safe healer for leaked reasoning tags in visible provider text. Feed deltas to
/// [`Healer::push`] and call [`Healer::finish`] at the end; text inside reasoning tags goes to the
/// `reasoning` callback, everything else to `visible`. A tool-call frame's payload is never
/// rewritten. Callbacks return `false` to stop.
#[derive(Default)]
pub struct Healer {
    pending: String,
    channel: Channel,
    dialect: Option<super::tool_dialect::ToolDialect>,
    // In an explicit dialect only a call at the beginning of the visible answer is opaque.
    answer_started: bool,
    // A reasoning tag has been read, so a later closing tag is not the first thing in the reply.
    tagged: bool,
}

impl Healer {
    /// A healer for replies in `dialect`, where only a call at the start of the answer is opaque.
    pub fn for_dialect(dialect: Option<super::tool_dialect::ToolDialect>) -> Self {
        Self {
            dialect,
            channel: if dialect.is_some()
                && dialect != Some(super::tool_dialect::ToolDialect::Inkling)
            {
                Channel::Text
            } else {
                Channel::FrameStart
            },
            ..Default::default()
        }
    }
    pub fn push(
        &mut self,
        chunk: &str,
        visible: &mut impl FnMut(&str) -> bool,
        reasoning: &mut impl FnMut(&str) -> bool,
    ) -> bool {
        self.pending.push_str(chunk);
        loop {
            let markers: &[(&str, Channel)] = match self.channel {
                Channel::FrameStart => {
                    // Only a complete header at a message boundary establishes Inkling framing.
                    let rest = self.pending.trim_start();
                    let spaces = self.pending.len() - rest.len();
                    if spaces > 0 && !visible(&self.pending[..spaces]) {
                        return false;
                    }
                    self.pending.drain(..spaces);
                    if let Some(&(tag, channel)) = FRAME_HEADERS
                        .iter()
                        .find(|(tag, _)| self.pending.starts_with(tag))
                    {
                        self.pending.drain(..tag.len());
                        self.channel = channel;
                    } else if FRAME_HEADERS
                        .iter()
                        .any(|(tag, _)| tag.starts_with(&self.pending))
                    {
                        return true;
                    } else {
                        self.channel = match inkling::header(&self.pending) {
                            inkling::Header::Incomplete => return true,
                            inkling::Header::Other => Channel::Text,
                            inkling::Header::Call { .. } => Channel::ToolPayload,
                        };
                    }
                    continue;
                }
                // The tool parser owns this frame. In particular, never rewrite reasoning tags
                // inside JSON string arguments (e.g. a file's contents).
                Channel::ToolPayload => &[],
                Channel::InklingText | Channel::InklingThinking => {
                    &[("<|end_message|>", Channel::FrameStart)]
                }
                Channel::Text | Channel::Think => &[
                    ("<think>", Channel::Think),
                    ("<thinking>", Channel::Think),
                    ("</think>", Channel::Text),
                    ("</thinking>", Channel::Text),
                ],
            };
            let next = markers
                .iter()
                .filter_map(|&(tag, channel)| self.pending.find(tag).map(|at| (at, tag, channel)))
                .min_by_key(|&(at, _, _)| at);
            // An Inkling call frame after unframed prose: the tool parser owns it from here, so
            // reasoning tags inside its arguments stay literal. Hold one still streaming in.
            let call = match self.channel {
                Channel::Text if let Some(dialect) = self.dialect => {
                    let text = self.pending.trim_start();
                    if self.answer_started {
                        None
                    } else {
                        dialect
                            .call_start(text)
                            .map(|complete| (self.pending.len() - text.len(), complete))
                    }
                }
                Channel::Text => inkling::find_call(&self.pending),
                _ => None,
            };
            if let Some((at, complete)) =
                call.filter(|&(at, _)| next.is_none_or(|(tag_at, _, _)| at < tag_at))
            {
                if at > 0 && !self.emit(&self.pending[..at], visible, reasoning) {
                    return false;
                }
                self.pending.drain(..at);
                if !complete {
                    return true;
                }
                self.channel = Channel::ToolPayload;
                continue;
            }
            if let Some((at, tag, channel)) = next {
                // An explicit dialect lifts only a whole answer. A closing tag with no opener
                // means the chat template opened the block, so what leads up to it is reasoning
                // and the answer, possibly a call, starts after it. Leading whitespace stays
                // visible so the split does not depend on how the text was chunked.
                let orphan_close = self.dialect.is_some()
                    && !self.tagged
                    && matches!((self.channel, channel), (Channel::Text, Channel::Text));
                self.tagged = true;
                if orphan_close {
                    let lead = at - self.pending[..at].trim_start().len();
                    if (lead > 0 && !visible(&self.pending[..lead]))
                        || (at > lead && !reasoning(&self.pending[lead..at]))
                    {
                        return false;
                    }
                    self.answer_started = false;
                } else {
                    if at > 0 && !self.emit(&self.pending[..at], visible, reasoning) {
                        return false;
                    }
                    self.answer_started |= matches!(self.channel, Channel::Text)
                        && !self.pending[..at].trim().is_empty();
                }
                self.pending.drain(..at + tag.len());
                self.channel = channel;
                continue;
            }
            // Keep an entire delta when it is itself a proper marker prefix (even just `<`).
            let call_starts: &[&str] = match self.channel {
                Channel::Text if self.dialect.is_some() => &[],
                Channel::Text => &inkling::STARTS,
                _ => &[],
            };
            let keep = markers
                .iter()
                .map(|(tag, _)| *tag)
                .chain(call_starts.iter().copied())
                .map(|tag| {
                    (1..tag.len().min(self.pending.len() + 1))
                        .rev()
                        .find(|&n| tag.is_char_boundary(n) && self.pending.ends_with(&tag[..n]))
                        .unwrap_or(0)
                })
                .max()
                .unwrap_or(0);
            let emit_len = self.pending.len() - keep;
            if emit_len > 0 {
                self.answer_started |= matches!(self.channel, Channel::Text)
                    && !self.pending[..emit_len].trim().is_empty();
                if !self.emit(&self.pending[..emit_len], visible, reasoning) {
                    return false;
                }
                self.pending.drain(..emit_len);
            }
            return true;
        }
    }

    pub fn finish(
        &mut self,
        visible: &mut impl FnMut(&str) -> bool,
        reasoning: &mut impl FnMut(&str) -> bool,
    ) -> bool {
        let pending = std::mem::take(&mut self.pending);
        self.emit(&pending, visible, reasoning)
    }

    fn emit(
        &self,
        text: &str,
        visible: &mut impl FnMut(&str) -> bool,
        reasoning: &mut impl FnMut(&str) -> bool,
    ) -> bool {
        if text.is_empty() {
            true
        } else if matches!(self.channel, Channel::Think | Channel::InklingThinking) {
            reasoning(text)
        } else {
            visible(text)
        }
    }
    /// Split an already accumulated reply into `(visible, reasoning)`.
    pub fn rewrite(mut self, text: &str) -> (String, String) {
        let mut visible = String::new();
        let mut reasoning = String::new();
        let mut push_visible = |part: &str| {
            visible.push_str(part);
            true
        };
        let mut push_reasoning = |part: &str| {
            reasoning.push_str(part);
            true
        };
        let _ = self.push(text, &mut push_visible, &mut push_reasoning);
        let _ = self.finish(&mut push_visible, &mut push_reasoning);
        (visible, reasoning)
    }
}

/// Remove leaked control markup from an already accumulated reply while retaining routed reasoning.
#[cfg(test)]
pub(crate) fn rewrite(text: &str) -> (String, String) {
    Healer::default().rewrite(text)
}

#[cfg(test)]
mod tests;
