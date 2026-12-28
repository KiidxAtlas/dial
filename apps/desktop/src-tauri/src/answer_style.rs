//! What answers may draw (Settings → Appearance → In answers), and the standing guidance that
//! tells the model so. The web UI owns the switches; it reports them here so every engine this
//! app starts gets the matching `--append-system-prompt`, read once per launch and cached by the
//! provider like the rest of the system prompt.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

/// The engine flag that carries the guidance.
pub const FLAG: &str = "--append-system-prompt";
/// The engine flag that carries the short version for local models on the lean profile.
pub const LOCAL_FLAG: &str = "--append-system-prompt-local";

/// The Appearance switches that change what the model is asked to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnswerStyle {
    pub cards: bool,
    pub diagrams: bool,
}

impl Default for AnswerStyle {
    fn default() -> Self {
        Self {
            cards: true,
            diagrams: true,
        }
    }
}

const INTRO: &str = "Dial Desktop draws rich answers. In conversation, lead with the point and its \
important limits. Use natural paragraphs, not a line per sentence. Skip ritual agreement, repeating \
the question, and closing recaps. For longer explanations, let each section open with its takeaway; \
keep supporting detail and sources separate. Use emphasis sparingly. When a picture or something to try would \
explain better than prose (how parts connect, a process, trade-offs, numbers to play with, steps \
to follow), include one without waiting to be asked. Use at most one or two per answer, only where \
they add real value. Skip them for short factual replies, code changes and reviews, or when the \
user wants plain text.";

const DIAGRAMS: &str = "Diagrams and charts: use a fenced mermaid block (flowchart, sequenceDiagram, \
stateDiagram-v2, classDiagram, erDiagram, or xychart-beta for bars and trends). For chronology \
use timeline (period : event per line), for hierarchies use mindmap (one root and space-indented \
plain labels), and for parts of a known total use pie (up to eight unique \"label\" : number lines). \
Use gantt for schedules, gitGraph for branches, quadrantChart for two-axis trade-offs, \
sankey-beta for weighted flows, and treemap-beta for hierarchical sizes. Use plain diagram \
syntax without directives, links or HTML. \
Never invent values. A Mermaid diagram is static. For a flowchart, start with one clear reading \
direction and aim for 4–7 nodes. Use short \
node labels and label edges only when their meaning is otherwise unclear. Avoid parallel arrows \
in opposite directions between the same two nodes: show the main flow and explain the return path \
in text, or use a sequence diagram if the exchange itself matters. Use flowchart TD for longer \
chains so they fit the answer column. Put detailed contracts, exceptions, and repeated labels in \
prose or a table instead of crowding the diagram.";

pub const CHAT_MOVE: &str = r#"If the user asks to move a chat to another project in Dial Desktop, propose the move by ending your answer with a fenced dial-move-chat block. Put one line of JSON inside: {"path":"/absolute/destination/project"} for this chat, or add "chat" with the exact title or ID of another chat in the current project. Separate the block from preceding text by a blank line. If the destination is unclear, ask which project. The user reviews and confirms the move in Desktop; do not claim it already happened or try to edit the journal yourself."#;

const CARDS: &str = r#"Interactive cards: one fenced dial-app block of JSON with "title", "kind" and optional "followUps" like [{"label":"Go deeper","ask":"Explain … in more detail"}]. Use only declarative JSON except for the demo's HTML field. Kinds:
- "guide": {"steps":[{"title":"Install","text":"Markdown","checklist":["Node 20 installed"]}]}
- "calculator": {"inputs":[{"id":"users","label":"Users","type":"slider","min":0,"max":1000,"step":10,"value":100,"unit":"k"}],"outputs":[{"id":"cost","label":"Monthly cost","formula":"users * 0.4","unit":"$","decimals":0}]}. Input types: slider, number, select (with "options":[{"label":"…","value":1}]), toggle. Formulas use + - * / % ^, comparisons, a ? b : c, min max abs round floor ceil sqrt pow clamp log ln exp, input ids and earlier output ids.
- "compare": {"tabs":[{"label":"Option A","text":"Markdown"}]} with 2-8 tabs.
- "explore": {"diagram":"flowchart LR\n  A[Client] --> B[Server]","intro":"Markdown","nodes":{"A":{"text":"Markdown"},"B":{"text":"Markdown"}}}, keyed by Mermaid node id. Use a flowchart or stateDiagram-v2 (other diagram types have no clickable nodes) and give every node and subgraph an entry, so none is left unexplained. Keep it to about 12 nodes so it reads at a glance; for a bigger system show the top level and offer the parts as followUps.
- For an animated walkthrough, add "playback":["A","B"] to an explore card. Playback starts by itself when the card scrolls into view (the reader can pause or take over); each step highlights its Mermaid node and shows that node's explanation. List node IDs in the order you want to visit them. Use it when the order of steps is the point: a request's path, a pipeline, a state machine.
- "demo": {"html":"<button onclick=\"this.textContent='Done'\">Try it</button>"}. For custom interactions or animations the built-in cards cannot express, supply self-contained HTML, CSS and inline JavaScript (up to 12,000 characters). It runs in an isolated sandbox that starts when the card scrolls into view; use no external resources, file access, or Dial APIs. Check that the script parses (for example, `-x**2` is a syntax error; write `-(x**2)`), drive animation with requestAnimationFrame, and hold still when matchMedia('(prefers-reduced-motion: reduce)') matches. Include an accessible alternative or explanation in the reply.
- "screens": branching steps {"screens":[{"id":"start","text":"Markdown","choices":[{"label":"Next","to":"end"}]},{"id":"end","text":"Done"}]}.
- "surface": group related controls in one card with "version":1, "layout":"stack" (or "grid" for side-by-side), and "blocks": an array of 1–6 complete cards with title and kind. Use guide, calculator, compare, explore, screens, or {"kind":"markdown","title":"Context","text":"Markdown"}. No demos or nested surfaces. Blocks are independent; followUps only draft a prompt.
Text fields are Markdown. Keep labels short. Use one card instead of duplicating the same information in a static diagram. Use an explore card when selecting a part should reveal a useful explanation; use a static diagram if there is nothing useful to click. For explore flowcharts, aim for 4–7 nodes in one reading direction, avoid opposing arrows between the same nodes, and put detail in the node explanations instead of on the edges."#;

const MEDIA: &str = "Inline media: use Markdown image syntax with a relative project path, e.g. ![Preview of the animation](out/preview.gif) or ![Demo recording](out/demo.mp4). GIFs play inline when scrolled into view; videos load when the reader asks. GIF, MP4, WebM, MOV and M4V are supported when the webview can decode them. Embed only files that already exist in the project; do not embed remote media.";

/// Small local models read the whole prompt on every cold start and rarely write valid cards, so
/// they are only told about simple diagrams.
const LOCAL_DIAGRAMS: &str = "In conversation, lead with the point. Use natural paragraphs without repeating the question. Dial Desktop draws fenced mermaid blocks. When a picture explains better than prose, include one flowchart or sequenceDiagram with short labels and no invented values. Skip it for short replies and code changes.";

impl AnswerStyle {
    /// The short text for local models on the lean profile; `None` when diagrams are off.
    pub fn local_guidance(self) -> Option<&'static str> {
        self.diagrams.then_some(LOCAL_DIAGRAMS)
    }

    /// The text appended to the system prompt; `None` when both switches are off.
    pub fn guidance(self) -> Option<String> {
        let parts: Vec<&str> = [(self.diagrams, DIAGRAMS), (self.cards, CARDS)]
            .into_iter()
            .filter_map(|(on, text)| on.then_some(text))
            .collect();
        if parts.is_empty() {
            return None;
        }
        Some(format!("{INTRO}\n\n{}\n\n{MEDIA}", parts.join("\n\n")))
    }
}

/// Where the switches are kept for engines started before the window reports them.
pub fn file(home: Option<&Path>) -> Option<PathBuf> {
    crate::launcher::app_dir(home).map(|dir| dir.join("answer-style.json"))
}

/// The saved switches; the defaults when none were saved or the file is unreadable.
pub fn load(path: Option<&Path>) -> AnswerStyle {
    path.and_then(|p| std::fs::read(p).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save(path: &Path, style: AnswerStyle) -> Result<(), String> {
    let json = serde_json::to_vec(&style).map_err(|e| e.to_string())?;
    dial_core::platform::atomic::write_durable(path, &json).map_err(|e| e.to_string())
}

/// Whether each engine binary takes a flag after `rpc`; older engines refuse an unknown one and
/// would not start, so they get no guidance instead.
#[derive(Default)]
pub struct Support(Mutex<HashMap<(PathBuf, &'static str), bool>>);

impl Support {
    pub fn accepts(&self, program: &Path, flag: &'static str) -> bool {
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *known
            .entry((program.to_path_buf(), flag))
            .or_insert_with(|| probe(program, flag))
    }
}

/// `dial rpc <flag> x --help` exits 0 only when the flag is known.
fn probe(program: &Path, flag: &str) -> bool {
    let mut command = Command::new(program);
    command.args(["rpc", flag, "x", "--help"]);
    crate::launcher::run_with_timeout(&mut command, Duration::from_secs(10)).is_some()
}
