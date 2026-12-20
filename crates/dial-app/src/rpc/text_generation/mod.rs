//! A single independent completion; never create an Agent, resolve project context or run a tool.
use super::{ErrorCode, Sender, coded, make_backend};
use crate::{config::types::Config, llm::Chat};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

#[derive(Default)]
pub(super) struct Job {
    interrupt: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Job {
    pub(super) fn start(
        &mut self,
        out: &Sender,
        id: &Value,
        params: &Value,
        load: impl FnOnce() -> Result<Config>,
    ) -> Result<()> {
        let prompt = params["prompt"]
            .as_str()
            .filter(|p| {
                !p.trim().is_empty()
                    && p.len() <= 32768
                    && params.as_object().is_some_and(|o| o.len() == 1)
            })
            .ok_or_else(|| {
                coded(
                    ErrorCode::InvalidParams,
                    "Expected a nonblank prompt up to 32 KiB",
                )
            })?;
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
        {
            return Err(coded(ErrorCode::Busy, "Already generating text"));
        }
        let config = load()?;
        let request = Chat {
            messages: vec![json!({"role":"user", "content":prompt})],
            tools: vec![],
            temperature: 0.7,
            max_tokens: 4096,
            seed: None,
        };
        let interrupt = self.interrupt.clone();
        let out = out.clone();
        let id = id.clone();
        self.worker = Some(
            thread::Builder::new()
                .name("generate-text".into())
                .spawn(move || {
                    let result = generate(&config, &request, interrupt, &mut |delta| {
                        out.emit(json!({"event":"text", "request_id":id, "delta":delta}))
                    });
                    out.result(&id, result);
                })
                .map_err(|_| coded(ErrorCode::InternalError, "Could not start generation"))?,
        );
        Ok(())
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.interrupt.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn generate(
    config: &Config,
    request: &Chat,
    interrupt: Arc<AtomicBool>,
    emit: &mut dyn FnMut(&str) -> bool,
) -> Result<Value> {
    let mut backend = make_backend(config)
        .map_err(|_| coded(ErrorCode::Refused, "Configure a default text model first"))?
        .without_steering();
    // Provider-owned agent protocols can act even when Chat.tools is empty.
    if !backend.allows_inference_restart() {
        return Err(coded(
            ErrorCode::Refused,
            "Select a non-agent model for text generation",
        ));
    }
    let mut bytes = 0usize;
    let result = backend.chat_with_control(
        None,
        request,
        config.worker_timeout_secs,
        Some(&mut |delta| {
            bytes = bytes.saturating_add(delta.len());
            bytes <= 65536 && emit(delta)
        }),
        &mut |_| {},
        interrupt,
    );
    backend.release();
    // Never return provider diagnostics, which may quote private input or credentials.
    let reply = result.map_err(|_| coded(ErrorCode::Failed, "Text generation failed"))?;
    if bytes > 65536
        || reply.text.len() > 65536
        || reply.text.trim().is_empty()
        || !reply.tool_calls.is_empty()
        || reply.finish_reason == "length"
    {
        return Err(coded(ErrorCode::Failed, "No complete text reply"));
    }
    Ok(json!({"text":reply.text}))
}
