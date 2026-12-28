//! A one-turn CLI controller using an owned stdio engine.
use crate::args::{Cli, Command};
use anyhow::{Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use dial::{
    config::paths::Layout,
    repl::{PrintExit, PrintUi},
};
use dial_client::{Client, Decision, Launch, Message};
use serde_json::json;
use std::{
    ffi::OsString,
    io::{self, BufRead, Read, Write},
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const CONTROL_TIMEOUT: Duration = Duration::from_secs(10);
// Launch arguments are bounded separately from native RPC frames; they contain no stdin image/text.
const MAX_PREAMBLE: usize = 16 * 1024 * 1024;
const INTERRUPT_GRACE: Duration = Duration::from_secs(3);

pub(crate) fn run(
    cli: Cli,
    layout: &Layout,
    argv: &[OsString],
    matches: &clap::ArgMatches,
) -> Result<()> {
    let started = Instant::now();
    // The child command line consists only of fixed worker selectors. Best effort scrub the
    // parent's positional prompt too on Linux so tools that inspect process lists cannot see it.
    let prompt: Vec<_> = cli.prompt.iter().map(String::as_str).collect();
    if !prompt.is_empty()
        && let Err(error) = dial::platform::argv::blank_arguments(&prompt)
    {
        eprintln!("dial: the prompt stays visible in the process list: {error}");
    }
    let (format, output_last_message, text, inline_image) = match &cli.command {
        Some(Command::Review(args)) => (
            args.output_format.unwrap_or(cli.output_format),
            args.output_last_message.as_deref(),
            String::new(),
            None,
        ),
        _ => {
            let (text, image) = crate::chat::print_input(&cli)?;
            (
                cli.output_format,
                cli.output_last_message.as_deref(),
                text,
                image,
            )
        }
    };
    let schema = cli
        .output_schema
        .as_deref()
        .map(dial::cli::print_output::load_schema)
        .transpose()?;
    let mut params = json!({"text":text.trim(), "unattended":true});
    if let Some(image) = inline_image {
        params["inline_images"] = json!([STANDARD.encode(image)]);
    }
    if let Some(schema) = schema {
        params["output_schema"] = schema;
    }
    // While reading stdin there is no live turn to cancel. The default Ctrl-C behavior can
    // terminate immediately, even if a producer never closes the pipe.
    let interrupt = dial::platform::interrupt::install_sigint();
    let mut client = {
        let preamble =
            serde_json::to_value(crate::args::print_launch_argv(argv, matches, &cli.prompt))?;
        ensure!(
            preamble.to_string().len() < MAX_PREAMBLE,
            "print launch arguments are too large"
        );
        Client::connect(
            &Launch::new(std::env::current_exe()?)
                .arg("--print-worker")
                .bootstrap(preamble)
                .tree_events(false),
            CONNECT_TIMEOUT,
        )
        .map_err(|error| match error {
            // The engine's own startup error is the whole story; that it arrived over a private
            // handshake is not something the user can act on.
            dial_client::ClientError::Handshake(message) => anyhow::anyhow!(message),
            other => other.into(),
        })?
    };
    ensure!(
        client.ready().raw["features"]["unattended_send"] == true,
        "running engine does not support unattended print turns"
    );
    let session = client.ready().session_id.clone();
    let model = client.ready().raw["model"].as_str().unwrap_or_default();
    let tools =
        serde_json::from_value(client.ready().raw["tools"].clone()).unwrap_or_else(|_| Vec::new());
    let mut ui = PrintUi::new(format, cli.allow);
    ui.set_structured_mode(params.get("output_schema").is_some());
    ui.set_print_thoughts(cli.print_thoughts);
    let approval = client.ready().raw["approval"].as_str().unwrap_or_default();
    ui.system(&session, model, approval, &layout.project_root, &tools);
    ui.check_output()?;
    ensure!(
        !interrupt.load(Ordering::SeqCst),
        "print interrupted before the turn started"
    );
    let id = client.request("send", params)?;
    let baseline = client.lost_events();
    let mut stop_deadline = None;
    let mut cancel_sent = false;
    let result = loop {
        if stop_deadline.is_none()
            && (interrupt.load(Ordering::SeqCst) || ui.check_output().is_err())
        {
            stop_deadline = Some(Instant::now() + INTERRUPT_GRACE);
        }
        if let Some(deadline) = stop_deadline {
            ensure!(
                Instant::now() < deadline,
                "print stopped before a terminal reply; turn outcome is unknown and the request will not be retried"
            );
            if !cancel_sent {
                let _ = client.request("abort", json!({}));
                cancel_sent = true;
            }
        }
        let message = client.poll(Duration::from_millis(50));
        ensure!(
            client.lost_events() == baseline,
            "lost print turn events; output is incomplete and the turn will not be retried"
        );
        match message {
            Some(Message::Event(event))
                if event.request_id() == Some(id) && event.session_id() == Some(&session) =>
            {
                if let Some(approval) = event.approval() {
                    if stop_deadline.is_none()
                        && !interrupt.load(Ordering::SeqCst)
                        && ui.check_output().is_ok()
                    {
                        let decision = if ui.rpc_approval(&approval.tool) {
                            Decision::Allow
                        } else {
                            Decision::Deny
                        };
                        client.approve(&approval.approval_id, decision, CONTROL_TIMEOUT)?;
                    }
                } else {
                    ui.rpc_event(&event.kind, &event.body);
                }
            }
            Some(Message::Response {
                id: response,
                result,
                ..
            }) if response == id => break result,
            Some(Message::ProtocolError(error)) => bail!("print protocol error: {error}"),
            Some(Message::Disconnected { .. }) => bail!(
                "engine disconnected before the print reply; turn outcome is unknown and the request will not be retried"
            ),
            _ => {}
        }
    };
    if let Err(error) = client.shutdown(CONTROL_TIMEOUT) {
        eprintln!("dial: private print engine teardown: {error}");
    }
    let code = ui.rpc_finish(
        result.as_ref().map_err(|error| error.message.as_str()),
        &session,
        started.elapsed(),
        output_last_message,
    )?;
    if code == 0 {
        Ok(())
    } else {
        if format == dial::repl::OutputFormat::Text
            && let Err(error) = &result
        {
            crate::fix::offer(&error.message);
        }
        Err(PrintExit(code).into())
    }
}

pub(crate) fn worker() {
    let result = (|| -> Result<()> {
        let mut line = Vec::new();
        io::stdin()
            .lock()
            .take(MAX_PREAMBLE as u64 + 1)
            .read_until(b'\n', &mut line)?;
        ensure!(
            line.len() <= MAX_PREAMBLE && line.ends_with(b"\n"),
            "invalid print launch preamble"
        );
        let argv: Vec<OsString> = serde_json::from_slice(&line)?;
        let (cli, matches) = crate::args::parse_print_launch(argv)?;
        crate::dispatch::real_main(cli, &matches, None)
    })();
    if let Err(error) = result {
        // Fatal startup uses the same RPC handshake error frame as the ordinary actor. The
        // frontend owns its text/JSON error presentation, so the child never prints a CLI result.
        let mut output = io::stdout().lock();
        let _ = writeln!(
            output,
            "{}",
            json!({"event":"fatal", "message":format!("{error:#}")})
        );
    }
}
