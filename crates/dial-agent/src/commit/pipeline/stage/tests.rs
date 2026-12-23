use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::commit::backend::{CommitBackend, Completion};
use crate::config::types::Config;
use crate::llm::{Chat, Reply};

struct Canned {
    reply: &'static str,
    calls: AtomicUsize,
}

impl CommitBackend for Canned {
    fn complete(&self, _config: &Config, _request: &Chat) -> Result<Completion, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(Completion {
            reply: Reply {
                text: self.reply.to_owned(),
                ..Reply::default()
            },
            cost_usd: None,
        })
    }
}

fn generate(reply: &'static str, diff: &str) -> (GenerationResult, usize) {
    let backend = Canned {
        reply,
        calls: AtomicUsize::new(0),
    };
    let generation = GenerationConfig {
        cache_enabled: false,
        ..GenerationConfig::default()
    };
    let config = Config::default();
    let context = GenerationContext {
        project_names: vec!["demo".to_owned()],
        ..GenerationContext::default()
    };
    let inference = Inference::with_backend(&backend, &config, &generation);
    let result = generate_conventional_commit(
        &inference,
        &generation,
        GenerationInput {
            diff,
            stat: " src/lib.rs | 1 +\n",
            numstat: "1\t0\tsrc/lib.rs\n",
            context: &context,
        },
    )
    .expect("generation succeeds");
    (result, backend.calls.load(Ordering::SeqCst))
}

const DIFF: &str = "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1,2 @@\n fn a() {}\n+fn b() {}\n";

#[test]
fn every_message_costs_one_call_even_when_it_needs_repair() {
    let long = concat!(
        "# feat(api): added a helper that explains at very great length what it does and why it does it ",
        "and then continues well past the hard limit for a commit summary line\n\n- Added the helper."
    );
    for (reply, scope, summary) in [
        (
            "# feat(api): added helper",
            Some("api"),
            Some("added helper"),
        ),
        ("# feat(demo): added helper", None, Some("added helper")),
        (long, Some("api"), None),
    ] {
        let (result, calls) = generate(reply, DIFF);
        assert_eq!(calls, 1, "{reply}");
        assert_eq!(result.validation_error, None, "{reply}");
        assert_eq!(result.commit.scope.as_deref(), scope, "{reply}");
        if let Some(summary) = summary {
            assert_eq!(result.commit.summary, summary);
        }
        assert!(result.commit.summary.len() <= 72, "{:?}", result.commit);
    }
}

#[test]
fn whitespace_only_changes_need_no_model() {
    let diff = "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-fn a() {}\n+fn  a() {}\n";
    let (result, calls) = generate("unused", diff);
    assert_eq!(calls, 0);
    assert_eq!(result.commit.commit_type, "style");
}
