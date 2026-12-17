//! Invocation-local workers for bounded, ordered filesystem preparation. Callers decide which
//! jobs may be speculated; only their coordinator accounts for budgets or publishes observations.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};

pub(super) type OrderedMap<'a, I, O> = dyn FnMut(&[I]) -> Vec<O> + 'a;

struct Batch<I> {
    items: Vec<I>,
    next: AtomicUsize,
}

/// Start threads only when the caller submits a parallel batch. Each lane starts on its own
/// initial slot and steals remaining items dynamically via an atomic index, eliminating wave
/// barrier stalls while scattering results back into exact input order. Dropping the channels
/// stops idle workers and the scope joins them before the tool returns.
pub(super) fn with_workers<I, O, R>(
    width: usize,
    mut work: impl FnMut(I) -> O + Clone + Send,
    run: impl FnOnce(&mut OrderedMap<'_, I, O>) -> R,
) -> R
where
    I: Clone + Send + Sync,
    O: Send,
{
    std::thread::scope(|scope| {
        type Lane<I, O> = (
            mpsc::SyncSender<(usize, Arc<Batch<I>>)>,
            mpsc::Receiver<Vec<(usize, O)>>,
        );
        let mut lanes: Vec<Lane<I, O>> = Vec::new();
        let mut limit = width;
        run(&mut |items| {
            if limit < 2 || items.len() < 2 {
                return items.iter().cloned().map(&mut work).collect();
            }
            while lanes.len() < limit.min(items.len()) {
                let (submit, jobs) = mpsc::sync_channel::<(usize, Arc<Batch<I>>)>(1);
                let (done, results) = mpsc::sync_channel::<Vec<(usize, O)>>(1);
                let mut work = work.clone();
                let worker = std::thread::Builder::new().spawn_scoped(scope, move || {
                    for (first, batch) in jobs {
                        let mut local = Vec::new();
                        local.push((first, work(batch.items[first].clone())));
                        loop {
                            let idx = batch.next.fetch_add(1, Ordering::Relaxed);
                            if idx >= batch.items.len() {
                                break;
                            }
                            local.push((idx, work(batch.items[idx].clone())));
                        }
                        if done.send(local).is_err() {
                            break;
                        }
                    }
                });
                if worker.is_err() {
                    limit = lanes.len();
                    break;
                }
                lanes.push((submit, results));
            }
            if lanes.is_empty() {
                return items.iter().cloned().map(&mut work).collect();
            }
            let active = lanes.len().min(items.len());
            let batch = Arc::new(Batch {
                items: items.to_vec(),
                next: AtomicUsize::new(active),
            });
            for (slot, (submit, _)) in lanes[..active].iter().enumerate() {
                submit
                    .send((slot, Arc::clone(&batch)))
                    .expect("filesystem worker stopped");
            }
            let mut out: Vec<Option<O>> = (0..items.len()).map(|_| None).collect();
            for (_, results) in &lanes[..active] {
                for (idx, value) in results.recv().expect("filesystem worker stopped") {
                    out[idx] = Some(value);
                }
            }
            out.into_iter()
                .map(|slot| slot.expect("every batch item must produce a result"))
                .collect()
        })
    })
}

#[cfg(test)]
mod tests;
