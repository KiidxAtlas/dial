use super::*;

#[cfg(windows)]
const FOLDER: (&str, &str) = ("C:%5CMy%20work", "C:\\My work");
#[cfg(not(windows))]
const FOLDER: (&str, &str) = ("/work/My%20app", "/work/My app");

#[test]
fn reads_each_action() {
    assert_eq!(parse("dial://"), Link::Show);
    assert_eq!(
        parse(&format!("DIAL://Open/?path={}", FOLDER.0)),
        Link::Open {
            path: FOLDER.1.into()
        }
    );
    assert_eq!(
        parse("dial://prompt?text=Fix+it%0D%0AThen%20test"),
        Link::Prompt {
            text: "Fix it\nThen test".into()
        }
    );
}

#[test]
fn refuses_unclear_or_unsafe_links() {
    let long = format!("dial://prompt?text={}", "a".repeat(MAX_TEXT + 1));
    for link in [
        "dial://run?command=ls",
        "dial://open/extra?path=/work",
        "dial://open",
        "dial://open?path=%20",
        "dial://open?path=work/app",
        "dial://open?path=%5C%5Cserver%5Cshare",
        "dial://open?path=//server/share",
        "dial://open?path=/work%0Aapp",
        "dial://open?path=/work%E2%80%AEapp",
        "dial://prompt",
        "dial://prompt?text=hi%00",
        "dial://prompt?text=hi%F3%A0%81%81",
        "https://prompt?text=hi",
        long.as_str(),
    ] {
        assert!(matches!(parse(link), Link::Invalid { .. }), "{link}");
    }
}

#[test]
fn recognises_the_scheme_only() {
    assert!(is_link("dial://open") && is_link("DIAL:x"));
    assert!(!is_link("dial") && !is_link("dialog://x") && !is_link("/dial:/x"));
}

#[test]
fn the_queue_is_bounded_and_drops_repeats() {
    let links = Links::new(Some(Link::Show));
    links.push(Link::Show);
    for i in 0..10 {
        links.push(Link::Prompt {
            text: i.to_string(),
        });
    }
    assert_eq!(links.take().len(), MAX_PENDING);
    assert!(links.take().is_empty());
}
