use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::*;
use crate::agent::modes::cleanse::Severity;

fn diag(file: Option<&str>, line: Option<u64>, message: &str) -> Diagnostic {
    Diagnostic {
        checker: "tsc".into(),
        file: file.map(str::to_owned),
        line,
        column: None,
        end_line: None,
        end_column: None,
        code: Some("TS1".into()),
        severity: Severity::Error,
        message: message.into(),
        suggestion: Some("fix it".into()),
    }
}

struct SequenceChecker {
    reports: Vec<Report>,
    calls: AtomicUsize,
}

impl SequenceChecker {
    fn new(reports: Vec<Report>) -> Self {
        Self {
            reports,
            calls: AtomicUsize::new(0),
        }
    }
}

impl Checker for SequenceChecker {
    fn check(&self, _cancelled: &(dyn Fn() -> bool + Sync)) -> Report {
        let index = self.calls.fetch_add(1, Ordering::SeqCst);
        self.reports
            .get(index)
            .cloned()
            .unwrap_or_else(|| self.reports.last().cloned().unwrap_or_default())
    }
}

#[derive(Default)]
struct RecordingWorker {
    waves: Vec<Vec<Assignment>>,
    cancel_after_wave: Option<usize>,
}

impl Worker for RecordingWorker {
    fn repair(&mut self, assignment: &Assignment) -> Result<Dispatch> {
        self.waves.push(vec![assignment.clone()]);
        Ok(Dispatch::Done)
    }

    fn repair_batch(
        &mut self,
        assignments: &[Assignment],
        _cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<(usize, Dispatch)> {
        self.waves.push(assignments.to_vec());
        if self.cancel_after_wave == Some(self.waves.len()) {
            return Ok((assignments.len(), Dispatch::Cancelled));
        }
        Ok((assignments.len(), Dispatch::Done))
    }
}

#[test]
fn dispatches_disjoint_files_in_concurrent_wave_with_peer_summaries() {
    let checker = SequenceChecker::new(vec![
        Report {
            diagnostics: vec![
                diag(Some("a.ts"), Some(1), "err a"),
                diag(Some("b.ts"), Some(1), "err b"),
                diag(Some("c.ts"), Some(1), "err c"),
            ],
        },
        Report::default(),
    ]);
    let mut worker = RecordingWorker::default();
    let outcome = run(&checker, &mut worker, 3, &|| false).unwrap();
    assert_eq!(outcome.status, LoopStatus::Clean);
    assert_eq!(outcome.workers, 3);
    assert_eq!(worker.waves.len(), 1);
    let wave = &worker.waves[0];
    assert_eq!(wave.len(), 3);
    assert_eq!(wave[0].index, 1);
    assert_eq!(wave[1].index, 2);
    assert_eq!(wave[2].index, 3);
    assert_eq!(wave[0].peers.len(), 2);
    assert!(wave[0].peers.iter().any(|p| p.contains("Worker 2:")));
    assert!(wave[0].peers.iter().any(|p| p.contains("Worker 3:")));
    assert!(!wave[0].peers.iter().any(|p| p.contains("Worker 1:")));
}

#[test]
fn single_agent_leaves_peers_empty_and_respects_sequential_default() {
    struct SequentialOnly {
        seen: Vec<Assignment>,
    }
    impl Worker for SequentialOnly {
        fn repair(&mut self, assignment: &Assignment) -> Result<Dispatch> {
            self.seen.push(assignment.clone());
            Ok(Dispatch::Done)
        }
    }

    let checker = SequenceChecker::new(vec![
        Report {
            diagnostics: vec![
                diag(Some("a.ts"), Some(1), "err a"),
                diag(Some("b.ts"), Some(1), "err b"),
            ],
        },
        Report::default(),
    ]);
    let mut worker = SequentialOnly { seen: Vec::new() };
    let outcome = run(&checker, &mut worker, 1, &|| false).unwrap();
    assert_eq!(outcome.status, LoopStatus::Clean);
    assert_eq!(outcome.workers, 1);
    assert_eq!(worker.seen.len(), 1);
    assert!(worker.seen[0].peers.is_empty());
}

#[test]
fn cancellation_stops_loop_and_reports_dispatched_workers() {
    let checker = SequenceChecker::new(vec![Report {
        diagnostics: vec![
            diag(Some("a.ts"), Some(1), "err a"),
            diag(Some("b.ts"), Some(1), "err b"),
        ],
    }]);
    let mut worker = RecordingWorker {
        waves: Vec::new(),
        cancel_after_wave: Some(1),
    };
    let cancelled = AtomicBool::new(false);
    let outcome = run(&checker, &mut worker, 2, &|| {
        cancelled.load(Ordering::SeqCst)
    })
    .unwrap();
    assert_eq!(outcome.status, LoopStatus::Cancelled);
    assert_eq!(outcome.workers, 2);
    assert_eq!(outcome.unresolved.len(), 2);
}
