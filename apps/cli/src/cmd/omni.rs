//! Explicit local model acquisition, foreground serving and a synthetic decision probe.
use crate::args::{Cli, OmniCommand};
use crate::overlay::overlay;
use anyhow::{Context, Result, ensure};
use decision::runtime::{MODEL_ARGS, llama, server, server_command};
use dial::config::{omni, paths::Layout, types::Config};
use dial::llm::decision;

pub(crate) fn run(cli: &Cli, layout: &Layout, action: &OmniCommand) -> Result<()> {
    if matches!(action, OmniCommand::Install) {
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let llama_server = match server() {
            Ok(path) => path,
            Err(_) => {
                eprintln!("llama-server not found; installing llama-cpp via Dial setup…");
                dial::setup::deps::run::install_and_save(
                    layout,
                    "llama-cpp",
                    &cancel,
                    &mut |line| {
                        if !line.trim().is_empty() {
                            eprintln!("{line}");
                        }
                    },
                )
                .context("auto-installing llama-cpp for Omni")?;
                server()?
            }
        };
        let downloader =
            llama_server.with_file_name(format!("llama{}", std::env::consts::EXE_SUFFIX));
        if downloader.is_file() {
            let status = llama(&downloader)
                .arg("download")
                .args(MODEL_ARGS)
                .status()
                .with_context(|| format!("running {}", downloader.display()))?;
            ensure!(status.success(), "llama download failed ({status})");
        } else {
            let config = Config::load(layout, Some(overlay(cli)?))?;
            let mut python = dial::llm::download::hub_python(&layout.user_dir, &config.python);
            if !python.is_file() {
                eprintln!("Installing Hugging Face download helper…");
                dial::setup::deps::run::install_and_save(
                    layout,
                    dial::llm::download::HUB_HELPER,
                    &cancel,
                    &mut |line| {
                        if !line.trim().is_empty() {
                            eprintln!("{line}");
                        }
                    },
                )?;
                python = dial::llm::download::hub_python(&layout.user_dir, &config.python);
            }
            let repo_dir = dial::llm::download::ensure_local_model_with(
                &python,
                "LiquidAI/d1-Omni-2B-GGUF",
                &dial::llm::download::Choice::Auto,
                &cancel,
                &|line| {
                    if !line.trim().is_empty() {
                        eprintln!("{line}");
                    }
                },
            )?;
            let target_dir = dial::config::paths::models_dir(&layout.user_dir).join(omni::MODEL);
            std::fs::create_dir_all(&target_dir)?;
            for file in ["d1-Omni-2B-Q8_0.gguf", "mmproj-d1-Omni-2B-Q8_0.gguf"] {
                let src = std::path::Path::new(&repo_dir).join(file);
                let dst = target_dir.join(file);
                if src.is_file() && !dst.exists() {
                    std::fs::copy(&src, &dst)?;
                }
            }
        }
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
        if matches!(action, OmniCommand::Check { json: true }) {
            return dial::cli::out::json(&serde_json::json!({ "ok": true, "endpoint": endpoint }));
        }
        println!(
            "Omni text decision passed at {endpoint}. Select Omni for the decision role to use it."
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests;
