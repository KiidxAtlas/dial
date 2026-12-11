//! Explicit local model acquisition, foreground serving and a synthetic decision probe.
use crate::args::{Cli, OmniCommand};
use crate::overlay::overlay;
use anyhow::{Context, Result, ensure};
use dial::config::{omni, paths::Layout, types::Config};
use dial::llm::{decision, local_format};
use std::{net::SocketAddr, path::Path, process::Command};

const MODEL_ARGS: [&str; 3] = ["-hf", "LiquidAI/d1-Omni-2B-GGUF:Q8_0", "--mmproj-auto"];

fn llama(path: &Path) -> Command {
    let mut command = Command::new(path);
    // Do not inherit another server's model overrides, tools, RPC destinations or prompt logs.
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("LLAMA_ARG_")
        {
            command.env_remove(key);
        }
    }
    command
}

fn server_command(server: &Path, endpoint: &str) -> Result<Command> {
    let addr = endpoint
        .trim_start_matches("http://")
        .parse::<SocketAddr>()?;
    ensure!(addr.ip().is_loopback(), "Omni requires loopback");
    let mut command = llama(server);
    // System One needs an entire question (including media) in one physical batch.
    command.args(MODEL_ARGS).args([
        "--offline",
        "--sleep-idle-seconds",
        "120",
        "--alias",
        omni::MODEL,
        "-c",
        "8192",
        "-b",
        "8192",
        "-ub",
        "8192",
        "--parallel",
        "1",
        "--host",
        &addr.ip().to_string(),
        "--port",
        &addr.port().to_string(),
    ]);
    Ok(command)
}

pub(crate) fn run(cli: &Cli, layout: &Layout, action: &OmniCommand) -> Result<()> {
    let server = || {
        local_format::llama_server().context(
        "Install recent llama.cpp with System One support and put llama-server on PATH or set DIAL_LLAMA_SERVER",
    )
    };
    if matches!(action, OmniCommand::Install) {
        let downloader = server()?.with_file_name(format!("llama{}", std::env::consts::EXE_SUFFIX));
        let status = llama(&downloader).arg("download").args(MODEL_ARGS).status()
            .with_context(|| format!("Install recent llama.cpp with `llama download` alongside llama-server (expected {})", downloader.display()))?;
        ensure!(status.success(), "llama download failed ({status})");
        println!("Omni cached. Run `dial omni start`, then `dial omni check` in another terminal.");
        return Ok(());
    }

    // Probe or serve before selection, without persisting any changes to the user's decision role.
    let mut config = Config::load(layout, Some(overlay(cli)?))?;
    let selection = omni::selection(&config);
    config.model_roles.insert("decision".into(), selection);
    let endpoint = decision::endpoint(&config)?;
    if matches!(action, OmniCommand::Start) {
        eprintln!("Starting Omni on {endpoint} in the foreground (Ctrl+C to stop)…");
        let status = server_command(&server()?, &endpoint)?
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
