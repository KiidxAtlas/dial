//! What the agent knows about a board's pins, and the wiring it draws for the user. A plan
//! is checked against the same pin facts the panel shows before the user sees it.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Power,
    Ground,
    Io,
    Caution,
    Reserved,
}

#[derive(Deserialize)]
struct Pin {
    id: String,
    label: String,
    kind: Kind,
    functions: Vec<String>,
    note: Option<String>,
}

#[derive(Deserialize)]
pub struct Guide {
    id: String,
    name: String,
    logic: String,
    baud: u32,
    note: String,
    /// Whether every usable pin is listed; otherwise unlisted pins may still exist.
    complete: bool,
    pins: Vec<Pin>,
}

/// Generated from `boardProfiles.ts` by `scripts/board-pins.mjs`.
fn guides() -> &'static [Guide] {
    static GUIDES: OnceLock<Vec<Guide>> = OnceLock::new();
    GUIDES.get_or_init(|| {
        serde_json::from_str(include_str!("../../../src/boardPins.json")).expect("valid board pins")
    })
}

/// The boards with a pin guide, as `id (name)`.
pub fn known() -> String {
    let names: Vec<_> = guides()
        .iter()
        .map(|g| format!("{} ({})", g.id, g.name))
        .collect();
    names.join(", ")
}

pub fn guide(board: &str) -> Result<&'static Guide, String> {
    guides()
        .iter()
        .find(|g| g.id.eq_ignore_ascii_case(board) || g.name.eq_ignore_ascii_case(board))
        .ok_or_else(|| format!("No pin guide for {board:?}. Known boards: {}", known()))
}

impl Guide {
    /// The pin called `name`: its id or printed label.
    fn pin(&self, name: &str) -> Option<&Pin> {
        let name = name.trim();
        self.pins
            .iter()
            .find(|p| p.id.eq_ignore_ascii_case(name))
            .or_else(|| {
                self.pins
                    .iter()
                    .find(|p| p.label.eq_ignore_ascii_case(name))
            })
    }

    /// Every pin with what it can do and its catches.
    pub fn text(&self) -> String {
        let mut out = format!(
            "{} [board id: {}]. Logic level: {}. Usual baud rate: {}.\n{}\n",
            self.name, self.id, self.logic, self.baud, self.note
        );
        for pin in &self.pins {
            let kind = match pin.kind {
                Kind::Power => "power",
                Kind::Ground => "ground",
                Kind::Io => "free",
                Kind::Caution => "CAUTION",
                Kind::Reserved => "DO NOT USE",
            };
            out.push_str(&format!(
                "- {} [{kind}] {}",
                pin.id,
                pin.functions.join(", ")
            ));
            if let Some(note) = &pin.note {
                out.push_str(&format!(". {note}"));
            }
            out.push('\n');
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wire {
    /// The part's lead, such as `BME280 SDA`.
    pub part: String,
    pub pin: String,
    /// Anything in between, such as a resistor.
    pub via: Option<String>,
}

/// Checked wiring, as the chat and the Boards panel draw it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Plan {
    pub board: String,
    pub title: String,
    pub wires: Vec<Wire>,
    pub steps: Vec<String>,
    pub warnings: Vec<String>,
}

const MAX_WIRES: usize = 40;
const MAX_STEPS: usize = 12;
const MAX_TEXT: usize = 300;

/// The checked plan for a `board_wire` call's arguments.
pub fn from_args(args: &Value) -> Result<Plan, String> {
    let field = |key: &str| args.get(key).and_then(Value::as_str);
    let guide = guide(field("board").ok_or("Give `board`")?)?;
    let wires = serde_json::from_value(args["wires"].clone())
        .map_err(|e| format!("`wires` is a list of {{part, pin, via?}}: {e}"))?;
    let steps = match args.get("steps") {
        Some(steps) => serde_json::from_value(steps.clone())
            .map_err(|e| format!("`steps` is a list of text: {e}"))?,
        None => Vec::new(),
    };
    plan(guide, field("title").unwrap_or_default(), wires, steps)
}

/// Check `wires` against `guide`. Pins the board needs for itself are refused; everything the
/// user should know before connecting is a warning.
pub fn plan(
    guide: &Guide,
    title: &str,
    mut wires: Vec<Wire>,
    steps: Vec<String>,
) -> Result<Plan, String> {
    if wires.is_empty() || wires.len() > MAX_WIRES || steps.len() > MAX_STEPS {
        return Err(format!(
            "Give 1 to {MAX_WIRES} wires and at most {MAX_STEPS} steps"
        ));
    }
    let texts = wires
        .iter()
        .flat_map(|w| [Some(&w.part), Some(&w.pin), w.via.as_ref()])
        .flatten()
        .chain(&steps);
    if title.trim().is_empty()
        || title.len() > MAX_TEXT
        || texts
            .into_iter()
            .any(|t| t.trim().is_empty() || t.len() > MAX_TEXT)
    {
        return Err(format!(
            "The title, parts, pins and steps are each 1 to {MAX_TEXT} bytes"
        ));
    }
    let mut warnings = Vec::new();
    let mut signals: Vec<(String, usize)> = Vec::new();
    let mut grounded = false;
    for wire in &mut wires {
        let Some(pin) = guide.pin(&wire.pin) else {
            if guide.complete {
                let pins: Vec<_> = guide.pins.iter().map(|p| p.id.as_str()).collect();
                return Err(format!(
                    "The {} has no pin {:?}. Its pins: {}",
                    guide.name,
                    wire.pin,
                    pins.join(", ")
                ));
            }
            grounded |= wire.pin.to_ascii_uppercase().starts_with("GND");
            warnings.push(format!(
                "{} is not in Dial's short guide for this board. Check it against the maker's pinout.",
                wire.pin
            ));
            continue;
        };
        wire.pin.clone_from(&pin.id);
        let note = pin.note.as_deref().unwrap_or_default();
        match pin.kind {
            Kind::Reserved => {
                return Err(format!(
                    "{} cannot be used for {}: {} {note}",
                    pin.id,
                    wire.part,
                    pin.functions.join(", ")
                ));
            }
            Kind::Ground => grounded = true,
            Kind::Power => {
                // A header with several 5 V pins numbers the later ones, as in `5V_2`.
                let five = pin.id == "VBUS" || pin.id == "5V" || pin.id.starts_with("5V_");
                if five && guide.logic.contains("not 5 V tolerant") {
                    warnings.push(format!(
                        "{} runs on 5 V, but the board's signal pins take 3.3 V at most. Use a level shifter on any signal it sends back at 5 V.",
                        wire.part
                    ));
                }
            }
            Kind::Io | Kind::Caution => {
                if pin.kind == Kind::Caution {
                    warnings.push(format!("{}: {note}", pin.id));
                }
                match signals.iter_mut().find(|(id, _)| *id == pin.id) {
                    Some((_, uses)) => *uses += 1,
                    None => signals.push((pin.id.clone(), 1)),
                }
            }
        }
    }
    for (pin, uses) in signals {
        if uses > 1 {
            warnings.push(format!(
                "{pin} has {uses} connections. That is right for a shared bus such as I²C, or a pull-up or pull-down resistor."
            ));
        }
    }
    if !grounded {
        warnings.push("Nothing connects to ground. Parts need a shared ground to work.".into());
    }
    warnings.dedup();
    Ok(Plan {
        board: guide.id.clone(),
        title: title.trim().into(),
        wires,
        steps,
        warnings,
    })
}

#[cfg(test)]
mod tests;
