//! `/image generate <prompt>`, `/image gif <prompt>` and `/image edit <file> <prompt>`: run
//! `image_gen` with the typed prompt directly, without a model turn. Approval, plan mode and
//! mutation authority are the agent's (`Agent::generate_image`); the output is a new file named
//! from the prompt (in the workspace root, or beside the edited source), never an existing one,
//! and an edited source is only read. `gif` asks the same tool for an animated `.gif`.
use crate::agent::Agent;
use crate::app::direct_image::{ImageRequest, USAGE, destination, parse};
use crate::app::{App, Bridge, Shell, Step};
use crate::storage::redact::redact_text;
use anyhow::Result;
use std::sync::atomic::Ordering;

pub(super) fn run(
    shell: &mut Shell,
    app: &App,
    agent: &mut Agent<'_>,
    name: &str,
    args: &str,
) -> Option<Result<Step>> {
    if name != "image" {
        return None;
    }
    let Some(request) = parse(args) else {
        shell.note("Image", USAGE);
        return Some(Ok(Step::Done));
    };
    Some(generate(shell, app, agent, request))
}

fn generate(
    shell: &mut Shell,
    app: &App,
    agent: &mut Agent<'_>,
    request: ImageRequest<'_>,
) -> Result<Step> {
    let output = match destination(agent, &request) {
        Ok(path) => path,
        Err(error) => {
            shell.note("Image", redact_text(&format!("{error:#}")));
            return Ok(Step::Done);
        }
    };
    let action = request.action();
    let typed = match request.source {
        Some(source) => format!("/image {action} {source} {}", request.prompt),
        None => format!("/image {action} {}", request.prompt),
    };
    app.interrupt.store(false, Ordering::SeqCst);
    shell.transcript.push_user(&typed);
    shell.composer.set_busy(true);
    let result = {
        let mut bridge = Bridge::new(app, &mut *shell);
        bridge.repaint(true);
        agent.generate_image(request.prompt, &output, request.source, &mut bridge)
    };
    shell.composer.set_busy(false);
    shell.transcript.finish_turn();
    if let Err(error) = result {
        shell.note("Image", redact_text(&format!("{error:#}")));
    }
    Ok(Step::Done)
}

#[cfg(test)]
mod tests;
