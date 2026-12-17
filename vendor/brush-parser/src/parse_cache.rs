//! Bounded memoization for the parser and shell.

use std::hash::Hash;
use std::num::NonZeroUsize;
use std::sync::{Mutex, OnceLock};

/// Capacity of each independent Brush cache.
pub const CAPACITY: NonZeroUsize = NonZeroUsize::new(64).unwrap();

/// A separate process-wide LRU for each parsing operation.
pub type ParseCache<K, V> = OnceLock<Mutex<lru::LruCache<K, V>>>;

/// Cache only successful parses. Never hold a lock while parsing: nested shell
/// expressions may re-enter the same parser, and concurrent misses can race.
pub fn get_or_parse<K: Eq + Hash, V: Clone, E>(
    cache: &ParseCache<K, V>,
    key: K,
    parse: impl FnOnce(&K) -> Result<V, E>,
) -> Result<V, E> {
    let cache = cache.get_or_init(|| Mutex::new(lru::LruCache::new(CAPACITY)));
    let lock = || {
        cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    if let Some(value) = lock().get(&key) {
        return Ok(value.clone());
    }
    let value = parse(&key)?;
    lock().put(key, value.clone());
    Ok(value)
}

#[cfg(test)]
mod tests;
