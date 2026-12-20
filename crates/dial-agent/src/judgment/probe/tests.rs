use super::*;
use crate::judgment::Answer;

/// Replies scripted in order; records every prompt it was sent.
struct Script {
    probing: bool,
    replies: Vec<&'static str>,
    prompts: Vec<String>,
}

impl Script {
    fn new(probing: bool, replies: Vec<&'static str>) -> Self {
        Self {
            probing,
            replies,
            prompts: Vec::new(),
        }
    }

    fn next(&mut self, prompt: String) -> Result<Answer> {
        let index = self.prompts.len();
        self.prompts.push(prompt);
        let text = self
            .replies
            .get(index)
            .ok_or_else(|| anyhow!("no scripted reply left"))?;
        Ok(Answer {
            text: (*text).to_owned(),
            cost_usd: Some(0.5),
        })
    }

    fn prompt(&self, index: usize) -> Value {
        serde_json::from_str(&self.prompts[index]).unwrap()
    }
}

impl Backend for Script {
    fn answer(&mut self, question: &Question<'_>, retry: bool) -> Result<Answer> {
        self.next(super::super::user_prompt(question, retry))
    }

    fn probes(&self) -> bool {
        self.probing
    }

    fn answer_probing(
        &mut self,
        question: &Question<'_>,
        retry: bool,
        offer: &Offer<'_>,
    ) -> Result<Answer> {
        self.next(user_prompt(question, retry, offer))
    }
}

const CHOICES: [&str; 2] = ["fix", "wait"];

fn question() -> Question<'static> {
    Question {
        question: "Fix now or wait?",
        choices: &CHOICES,
        criteria: &[],
        context: "a failing round",
    }
}

fn probe(name: &'static str, fact: &str) -> Probe<'static> {
    Probe {
        name,
        description: "a fact",
        fact: fact.to_owned(),
    }
}

fn open(dir: &std::path::Path) -> cache::Cache {
    cache::Cache::open(&dir.join("judgment.db"), 1000, 100).unwrap()
}

#[test]
fn a_requested_fact_reaches_the_next_request_and_binds_the_cached_answer() {
    let dir = tempfile::tempdir().unwrap();
    let cache = open(dir.path());
    let probes = [probe("check_state", "passed=false"), probe("other", "one")];
    let mut backend = Script::new(
        true,
        vec![r#"{"probe":"check_state"}"#, r#"{"choice":"fix"}"#],
    );
    let judgment = judge_probed(Some(&cache), &mut backend, "m", &question(), &probes, 10).unwrap();
    assert_eq!(
        judgment,
        Judgment {
            choice: "fix".into(),
            cached: false,
            cost_usd: Some(1.0),
            facts: vec!["check_state".into()],
        }
    );
    let first = backend.prompt(0);
    assert!(first["probes"]["check_state"].is_string() && first["probes"]["other"].is_string());
    assert!(first.get("facts").is_none(), "{first}");
    let second = backend.prompt(1);
    assert_eq!(second["facts"]["check_state"], "passed=false");
    assert!(second["probes"].get("check_state").is_none(), "{second}");
    assert!(second["probes"]["other"].is_string());

    // Unchanged consulted fact: reused without a request, even when an unread fact changed.
    let mut silent = Script::new(true, Vec::new());
    let changed_other = [probe("check_state", "passed=false"), probe("other", "two")];
    let cached = judge_probed(
        Some(&cache),
        &mut silent,
        "m",
        &question(),
        &changed_other,
        11,
    )
    .unwrap();
    assert!(cached.cached);
    assert_eq!(cached.facts, ["check_state"]);
    assert!(silent.prompts.is_empty());

    // The consulted fact changed: ask again.
    let mut again = Script::new(true, vec![r#"{"choice":"wait"}"#]);
    let changed = [probe("check_state", "passed=true"), probe("other", "one")];
    let fresh = judge_probed(Some(&cache), &mut again, "m", &question(), &changed, 12).unwrap();
    assert_eq!((fresh.choice.as_str(), fresh.cached), ("wait", false));
    assert!(fresh.facts.is_empty());
}

#[test]
fn probe_requests_are_bounded_and_unoffered_probes_are_invalid() {
    let probes = [probe("a", "1"), probe("b", "2"), probe("c", "3")];
    let mut backend = Script::new(
        true,
        vec![
            r#"{"probe":"a"}"#,
            r#"{"probe":"b"}"#,
            // No probe is offered after MAX_PROBES reads, so this is an invalid reply.
            r#"{"probe":"c"}"#,
            r#"{"choice":"wait"}"#,
        ],
    );
    let judgment = judge_probed(None, &mut backend, "m", &question(), &probes, 1).unwrap();
    assert_eq!(judgment.choice, "wait");
    assert_eq!(judgment.facts, ["a", "b"]);
    assert_eq!(backend.prompts.len(), 4);
    for index in [2, 3] {
        let prompt = backend.prompt(index);
        assert!(prompt.get("probes").is_none(), "{prompt}");
        assert_eq!(prompt["facts"], json!({"a":"1","b":"2"}));
    }
    assert!(backend.prompt(3)["previous_reply"].is_string());

    let mut unknown = Script::new(true, vec![r#"{"probe":"zzz"}"#, r#"{"probe":"zzz"}"#]);
    let error = judge_probed(None, &mut unknown, "m", &question(), &probes, 1).unwrap_err();
    assert!(error.to_string().contains("attempts"), "{error:#}");
    assert_eq!(unknown.prompts.len(), MAX_ATTEMPTS);
}

#[test]
fn typed_backends_receive_every_fact_with_the_context() {
    let probes = [probe("a", "first fact"), probe("b", "second fact")];
    let mut backend = Script::new(false, vec![r#"{"choice":"fix"}"#]);
    let judgment = judge_probed(None, &mut backend, "m", &question(), &probes, 1).unwrap();
    assert_eq!(judgment.facts, ["a", "b"]);
    let context = backend.prompt(0)["context"].as_str().unwrap().to_owned();
    assert!(context.starts_with("a failing round"), "{context}");
    assert!(context.contains("first fact") && context.contains("second fact"));
}

#[test]
fn precedent_is_offered_only_after_outcomes_and_counts_recent_ones() {
    let dir = tempfile::tempdir().unwrap();
    let cache = open(dir.path());
    let now = 100 * 24 * 60 * 60;
    // Nothing recorded: no offer, so this is the plain judgment.
    let mut plain = Script::new(true, vec![r#"{"choice":"fix"}"#]);
    judge_probed(Some(&cache), &mut plain, "m", &question(), &[], now).unwrap();
    assert!(plain.prompt(0).get("probes").is_none());
    assert!(plain.prompts[0] == super::super::user_prompt(&question(), false));

    let id = question_id(&question());
    cache.record_outcome(&id, "fix", true, now - 5).unwrap();
    cache.record_outcome(&id, "fix", false, now - 4).unwrap();
    cache.record_outcome(&id, "wait", true, now - 3).unwrap();
    // Too old, another question, and a choice no longer listed do not count.
    cache
        .record_outcome(&id, "wait", false, now - PRECEDENT_WINDOW_SECS - 1)
        .unwrap();
    cache.record_outcome("other", "wait", false, now).unwrap();
    cache.record_outcome(&id, "gone", false, now).unwrap();
    let mut backend = Script::new(
        true,
        vec![r#"{"probe":"precedent"}"#, r#"{"choice":"wait"}"#],
    );
    let judgment = judge_probed(Some(&cache), &mut backend, "m2", &question(), &[], now).unwrap();
    assert_eq!(judgment.facts, [PRECEDENT]);
    let fact: Value =
        serde_json::from_str(backend.prompt(1)["facts"][PRECEDENT].as_str().unwrap()).unwrap();
    assert_eq!(
        fact,
        json!({"fix":{"helped":1,"not_helped":1},"wait":{"helped":1,"not_helped":0}})
    );
}

#[test]
fn outcomes_are_keyed_by_wording_and_choices_only() {
    let other_context = Question {
        context: "different situation",
        ..question()
    };
    assert_eq!(question_id(&question()), question_id(&other_context));
    let other_choices = Question {
        choices: &["fix", "later"],
        ..question()
    };
    assert_ne!(question_id(&question()), question_id(&other_choices));
}

#[test]
fn malformed_offers_are_refused_before_any_request() {
    for probes in [
        vec![probe("precedent", "x")],
        vec![probe("a", "x"), probe("a", "y")],
        vec![probe("has space", "x")],
        vec![probe("", "x")],
        (0..=MAX_OFFERED)
            .map(|_| probe("n", "x"))
            .collect::<Vec<_>>(),
    ] {
        let mut backend = Script::new(true, Vec::new());
        assert!(judge_probed(None, &mut backend, "m", &question(), &probes, 1).is_err());
        assert!(backend.prompts.is_empty());
    }
}

#[test]
fn long_facts_are_clipped_on_a_char_boundary() {
    let long = "é".repeat(MAX_FACT_CHARS + 50);
    let mut backend = Script::new(true, vec![r#"{"probe":"a"}"#, r#"{"choice":"fix"}"#]);
    judge_probed(
        None,
        &mut backend,
        "m",
        &question(),
        &[probe("a", &long)],
        1,
    )
    .unwrap();
    let sent = backend.prompt(1)["facts"]["a"].as_str().unwrap().to_owned();
    assert_eq!(sent.chars().count(), MAX_FACT_CHARS);
}
