//! Explicit local model acquisition, foreground serving and a synthetic decision probe.
use crate::args::{Cli, OmniCommand};
use crate::overlay::overlay;
use anyhow::{Context, Result, ensure};
use decision::runtime::{MODEL_ARGS, llama, server, server_command};
use dial::config::{omni, paths::Layout, types::Config};
use dial::llm::decision;

pub(crate) fn run(cli: &Cli, layout: &Layout, action: &OmniCommand) -> Result<()> {
    if matches!(action, OmniCommand::Install) {
        let downloader = server()?.with_file_name(format!("llama{}", std::env::consts::EXE_SUFFIX));
        let status = llama(&downloader).arg("download").args(MODEL_ARGS).status()
            .with_context(|| format!("Install recent llama.cpp with `llama download` alongside llama-server (expected {})", downloader.display()))?;
        ensure!(status.success(), "llama download failed ({status})");
        println!("Omni cached. Assign Decision → d1-Omni-2B for automatic startup.");
        return Ok(());
    }

    // Probe or serve before selection, without persisting any changes to the user's decision role.
    let mut config = Config::load(layout, Some(overlay(cli)?))?;
    let selection = omni::selection(&config);
    config.model_roles.insert("decision".into(), selection);
    let endpoint = decision::endpoint(&config)?;
    if matches!(action, OmniCommand::Start) {
        eprintln!("Starting Omni on {endpoint} in the foreground (Ctrl+C to stop)…");
        let status = server_command(&server()?, &endpoint, &config.user_dir)?
            .status()
            .context("starting llama-server")?;
        ensure!(
            status.success(),
            "llama-server failed ({status}); check the port and run `dial omni install` if the model is missing"
        );
    } else {
        let result = decision::choose(
            &config,
            "Which team should handle this request?",
            &[
                ("billing", "Charges and refunds"),
                ("technical", "Software faults"),
            ],
            "I was charged twice. Please refund the duplicate payment.",
            decision::Media::default(),
            45,
            Default::default(),
        )
        .with_context(|| format!("Omni check failed at {endpoint}; run `dial omni start`"))?;
        ensure!(
            result.label == "billing",
            "Unexpected Omni test answer: {}",
            result.label
        );
        println!(
            "Omni text decision passed at {endpoint}. Select Omni for the decision role to use it."
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests;
