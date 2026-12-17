use super::{ParseCache, get_or_parse};

#[test]
fn failures_are_retried_and_successes_are_cloned() {
    let cache = ParseCache::new();
    assert_eq!(get_or_parse(&cache, "a", |_| Err(())), Err(()));
    let mut result = get_or_parse(&cache, "a", |_| Ok::<_, ()>(vec![1])).unwrap();
    result.push(2);
    assert_eq!(get_or_parse(&cache, "a", |_| Err(())), Ok(vec![1]));
}

#[test]
fn hits_refresh_recency_and_failed_misses_do_not_evict() {
    let cache = ParseCache::new();
    let lookup = |key| get_or_parse(&cache, key, |_| Err(()));
    for key in 0..64 {
        assert_eq!(get_or_parse(&cache, key, |k| Ok::<_, ()>(*k)), Ok(key));
    }
    assert_eq!(lookup(64), Err(()));
    assert_eq!(lookup(0), Ok(0));
    assert_eq!(get_or_parse(&cache, 64, |_| Ok::<_, ()>(64)), Ok(64));
    assert_eq!(lookup(0), Ok(0));
    assert_eq!(lookup(1), Err(()));
    assert_eq!(lookup(64), Ok(64));
}
