//! Code callbacks run on the dispatcher thread, including callbacks from off-thread tool
//! workers. Carry the initiating wire offer across that synchronous dispatch: a callback's
//! ordinary catalog is intersected with it, never substituted for it.
use super::{ROUTES, Route, name, tool_offer};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::BTreeSet;

#[derive(Default)]
struct Offer {
    native: BTreeSet<String>,
    routes: BTreeSet<(&'static str, &'static str, &'static str)>,
}

thread_local! {
    static CURRENT: RefCell<Option<Offer>> = const { RefCell::new(None) };
}

pub(in crate::agent) fn with_callback_offer<T>(sent: &[Value], run: impl FnOnce() -> T) -> T {
    let mut offer = Offer::default();
    for schema in sent
        .iter()
        .filter(|schema| tool_offer::mark_of(schema).callable)
    {
        let Some(public) = name(schema) else {
            continue;
        };
        if let Some(actions) = schema[ROUTES].as_object() {
            offer.routes.extend(super::routes().filter_map(|route| {
                (route.public == public
                    && actions.get(route.action).and_then(Value::as_str) == Some(route.owner))
                .then_some((route.public, route.action, route.owner))
            }));
        } else {
            offer.native.insert(public.to_owned());
        }
    }
    struct Restore(Option<Offer>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT.with(|current| current.replace(self.0.take()));
        }
    }
    let _restore = Restore(CURRENT.with(|current| current.replace(Some(offer))));
    run()
}

pub(in crate::agent) fn callback_owner_available(owner: &str) -> bool {
    CURRENT.with_borrow(|current| {
        current.as_ref().is_none_or(|offer| {
            offer.native.contains(owner)
                || offer
                    .routes
                    .iter()
                    .any(|(_, _, available)| *available == owner)
        })
    })
}

pub(in crate::agent) fn callback_route_available(route: &Route) -> bool {
    CURRENT.with_borrow(|current| {
        current.as_ref().is_none_or(|offer| {
            offer.native.contains(route.owner)
                || offer
                    .routes
                    .contains(&(route.public, route.action, route.owner))
        })
    })
}

/// Unlike callback admission, a hint needs positive evidence of this exact public spelling on
/// the initiating request. A native owner or a callable sibling does not prove that evidence.
pub(in crate::agent) fn discovery_call_available(
    owner: &str,
    operation: Option<(&str, &str)>,
) -> bool {
    CURRENT.with_borrow(|current| {
        current.as_ref().is_some_and(|offer| match operation {
            Some((public, action)) => offer.routes.contains(&(public, action, owner)),
            None => offer.native.contains(owner),
        })
    })
}
