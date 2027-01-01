use super::*;

#[test]
fn addresses_are_completed_and_other_input_searches() {
    assert_eq!(
        normalize_url("https://tauri.app/x").unwrap(),
        "https://tauri.app/x"
    );
    assert_eq!(
        normalize_url("  example.com ").unwrap(),
        "https://example.com/"
    );
    assert_eq!(
        normalize_url("example.com/docs?a=1").unwrap(),
        "https://example.com/docs?a=1"
    );
    assert_eq!(
        normalize_url("localhost:5173").unwrap(),
        "http://localhost:5173/"
    );
    assert_eq!(
        normalize_url("127.0.0.1:8080/app").unwrap(),
        "http://127.0.0.1:8080/app"
    );
    assert_eq!(normalize_url("[::1]:3000").unwrap(), "http://[::1]:3000/");
    assert_eq!(
        normalize_url("app.localhost:3000").unwrap(),
        "http://app.localhost:3000/"
    );
    assert_eq!(normalize_url("about:blank").unwrap(), "about:blank");
    assert_eq!(
        normalize_url("rust borrow checker").unwrap(),
        "https://duckduckgo.com/?q=rust+borrow+checker"
    );
    assert_eq!(
        normalize_url("vue").unwrap(),
        "https://duckduckgo.com/?q=vue"
    );
    assert!(normalize_url("   ").is_err());
}

#[test]
fn only_web_pages_open() {
    assert!(normalize_url("file:///etc/passwd").is_err());
    assert!(normalize_url("tauri://localhost").is_err());
    assert!(
        normalize_url("javascript:alert(1)")
            .unwrap()
            .starts_with(SEARCH)
    );
    for (url, ok) in [
        ("https://a.b/", true),
        ("http://localhost:1/", true),
        ("about:blank", true),
        ("file:///etc/hosts", false),
        ("tauri://localhost/", false),
        ("javascript:alert(1)", false),
    ] {
        assert_eq!(allowed(&Url::parse(url).unwrap()), ok, "{url}");
    }
}

#[test]
fn page_info_is_read_whether_or_not_it_is_wrapped() {
    let page =
        r#"{"url":"http://x/","title":"X","selection":"sel","text":"body","errors":["boom"]}"#;
    let direct = parse_page(page).unwrap();
    assert_eq!(direct.title, "X");
    assert_eq!(direct.errors, ["boom"]);
    let wrapped = serde_json::to_string(page).unwrap();
    assert_eq!(parse_page(&wrapped).unwrap(), direct);
    assert_eq!(parse_page(r#"{"url":"u"}"#).unwrap().url, "u");
    assert!(parse_page("null").is_err());
}

#[test]
fn searches_use_the_chosen_engine_template() {
    for (template, query, url) in [
        (
            "https://www.google.com/search?q=%s",
            "rust borrow",
            "https://www.google.com/search?q=rust+borrow",
        ),
        (
            "https://kagi.com/search?q=%s",
            "a&b=c#d",
            "https://kagi.com/search?q=a%26b%3Dc%23d",
        ),
        (
            "https://search.brave.com/search?q=%s",
            "ünï",
            "https://search.brave.com/search?q=%C3%BCn%C3%AF",
        ),
    ] {
        assert_eq!(
            normalize_url_with(query, Some(template)).unwrap(),
            url,
            "{template}"
        );
    }
    // Addresses are not searched, and no template falls back to DuckDuckGo.
    assert_eq!(
        normalize_url_with("example.com", Some("https://g.co/?q=%s")).unwrap(),
        "https://example.com/"
    );
    assert_eq!(
        normalize_url_with("vue", Some("  ")).unwrap(),
        "https://duckduckgo.com/?q=vue"
    );
    for bad in [
        "https://g.co/?q=",
        "javascript:%s",
        "file:///%s",
        "not a url %s",
    ] {
        assert!(check_search_template(bad).is_err(), "{bad}");
        assert!(
            normalize_url_with("words here", Some(bad)).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn opening_a_file_serves_its_folder_until_the_tab_leaves() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("my page.html"), "<p>hi</p>").unwrap();
    let browser = Browser::default();
    let (id, _) = browser.tabs().ensure();
    let url = serve_file(&browser, id, &dir.path().join("my page.html")).unwrap();
    assert!(
        url.starts_with("http://127.0.0.1:") && url.ends_with("/my%20page.html"),
        "{url}"
    );
    assert!(allowed(&Url::parse(&url).unwrap()));
    browser.tabs().get_mut(id).unwrap().keep_local(&url);
    assert!(browser.tabs().get_mut(id).unwrap().local.is_some());
    browser
        .tabs()
        .get_mut(id)
        .unwrap()
        .keep_local("https://example.com/");
    assert!(browser.tabs().get_mut(id).unwrap().local.is_none());
    assert!(serve_file(&browser, id, dir.path()).is_err());
    assert!(serve_file(&browser, id + 1, &dir.path().join("my page.html")).is_err());
}

#[test]
fn browser_features_enables_devtools() {
    assert!(browser_features().devtools);
}

/// A tab list with `urls` as tabs, the last one active; ids are 1, 2, ….
fn tabs_with(urls: &[&str]) -> Tabs {
    let mut tabs = Tabs::default();
    for url in urls {
        tabs.add(url).unwrap();
    }
    tabs
}

#[test]
fn tabs_are_listed_in_order_with_the_active_one_named() {
    let mut tabs = tabs_with(&["https://a.test/", "https://b.test/"]);
    let state = tabs.state();
    assert_eq!(state.active_tab, 2);
    assert_eq!(state.url, "https://b.test/");
    assert_eq!(
        state.tabs,
        [
            TabState {
                id: 1,
                url: "https://a.test/".into(),
                title: String::new()
            },
            TabState {
                id: 2,
                url: "https://b.test/".into(),
                title: String::new()
            },
        ]
    );
    tabs.select(1).unwrap();
    assert_eq!(tabs.state().url, "https://a.test/");
    assert!(tabs.select(9).is_err());
    assert_eq!(
        tabs.state().active_tab,
        1,
        "a failed select changes nothing"
    );
}

#[test]
fn closing_a_tab_keeps_the_others_and_activates_a_neighbour() {
    let mut tabs = tabs_with(&["a", "b", "c"]);
    tabs.select(2).unwrap();
    tabs.remove(3).unwrap();
    assert_eq!(
        tabs.state().active_tab,
        2,
        "closing another tab keeps the active one"
    );
    tabs.remove(2).unwrap();
    assert_eq!(tabs.state().active_tab, 1, "the tab before takes over");
    assert_eq!(tabs.state().tabs.len(), 1);
    assert!(tabs.remove(2).is_err(), "closing twice is refused");
}

#[test]
fn closing_the_last_tab_leaves_a_blank_one() {
    let mut tabs = tabs_with(&["https://only.test/"]);
    tabs.remove(1).unwrap();
    let state = tabs.state();
    assert_eq!(state.tabs.len(), 1);
    assert_eq!(state.active_tab, state.tabs[0].id);
    assert_eq!(state.url, BLANK);
    assert_ne!(state.active_tab, 1, "ids are never reused");
}

#[test]
fn the_tab_count_is_capped() {
    let mut tabs = Tabs::default();
    for _ in 0..MAX_TABS {
        tabs.add(BLANK).unwrap();
    }
    assert!(tabs.add(BLANK).is_err());
    assert_eq!(tabs.state().tabs.len(), MAX_TABS);
}

#[test]
fn an_empty_browser_has_no_active_tab_until_one_is_ensured() {
    let mut tabs = Tabs::default();
    let state = tabs.state();
    assert_eq!((state.active_tab, state.tabs.len()), (0, 0));
    assert_eq!(tabs.ensure(), (1, true));
    assert_eq!(tabs.ensure(), (1, false));
}

#[test]
fn a_navigation_counts_only_when_it_is_the_active_tabs_exact_finished_address() {
    let url = Url::parse("http://localhost:3000/").unwrap();
    let mut tabs = tabs_with(&["http://localhost:3000/", "https://x.test/"]);
    let finished = |tabs: &mut Tabs, id: u64, started: u64, page: &str, loading: bool| {
        let tab = tabs.get_mut(id).unwrap();
        tab.started = started;
        tab.started_url = page.to_owned();
        tab.loading = loading;
    };
    for (page, started, loading, since, expected, case) in [
        // A same-origin page from before the call is not the page the agent asked for.
        (
            "http://localhost:3000/",
            5,
            false,
            5,
            false,
            "started before the call",
        ),
        (
            "http://localhost:3000/other",
            6,
            false,
            5,
            false,
            "same origin, other path",
        ),
        ("http://localhost:3000/", 6, true, 5, false, "still loading"),
        (
            "http://localhost:3000/",
            6,
            false,
            5,
            true,
            "exact and finished",
        ),
    ] {
        finished(&mut tabs, 2, started, page, loading);
        let nav = tabs.opened(&url, since);
        assert_eq!(nav.is_some(), expected, "{case}");
    }
    // A finished exact navigation in a background tab does not count while another tab is active.
    finished(&mut tabs, 2, 6, "https://x.test/", false);
    finished(&mut tabs, 1, 9, "http://localhost:3000/", false);
    assert!(tabs.opened(&url, 5).is_none(), "background tab");
}

#[test]
fn an_active_tab_redirect_counts_by_the_address_it_started_with() {
    let mut tabs = tabs_with(&["https://x.test/"]);
    let tab = tabs.get_mut(1).unwrap();
    tab.started = 3;
    tab.started_url = "https://example.com/".into();
    tab.url = "https://www.example.com/".into();
    assert!(
        tabs.opened(&Url::parse("https://example.com/").unwrap(), 0)
            .is_some()
    );
}

#[test]
fn restoring_tabs_requires_the_original_active_blank() {
    let mut tabs = tabs_with(&[BLANK, BLANK]);
    assert!(tabs.load_target(Some(1)).is_err());
    assert_eq!(tabs.load_target(Some(2)).unwrap(), 2);
    tabs.get_mut(2).unwrap().url = "https://example.test/".into();
    assert!(tabs.load_target(Some(2)).is_err());
    assert_eq!(tabs.load_target(None).unwrap(), 2);
    tabs.remove(2).unwrap();
    assert!(tabs.load_target(Some(2)).is_err());
    assert_eq!(tabs.load_target(Some(1)).unwrap(), 1);
}

#[test]
fn local_servers_lists_only_ports_that_answer_as_web_servers() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    let serve = |reply: &'static str| {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            // Closing with unread request bytes can reset the connection on Windows.
            let (mut stream, _) = listener.accept().unwrap();
            for line in BufReader::new(&stream).lines() {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            stream.write_all(reply.as_bytes()).unwrap();
        });
        port
    };
    // A missing page is still a running web server.
    let web = serve("HTTP/1.1 404 Not Found\r\n\r\n");
    let airplay = serve("HTTP/1.1 403 Forbidden\r\nServer: AirTunes/1\r\n\r\n");
    let other = serve("SSH-2.0-test\r\n");
    let closed = TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    assert_eq!(servers::answering(&[airplay, web, other, closed]), [web]);
}

#[test]
fn stop_is_offered_only_for_servers_dial_started_and_never_reaches_dial() {
    use servers::{Process, Target, target};
    let process = |pid, parent, group, command: &str| Process {
        pid,
        parent,
        group,
        command: command.into(),
    };
    let processes = [
        process(
            10,
            1,
            10,
            "/Applications/Dial.app/Contents/MacOS/dial-desktop",
        ),
        process(20, 10, 10, "/home/me/.local/bin/dial rpc"),
        process(30, 20, 10, "/opt/bin/llama-server -m model.gguf"),
        process(
            40,
            20,
            40,
            "/home/me/.local/bin/dial __embedded-shell run.sh",
        ),
        process(41, 40, 40, "npm run dev"),
        process(42, 41, 40, "node /x/vite.js --port 5173"),
        process(50, 10, 50, "-zsh"),
        process(51, 50, 51, "python3 -m http.server"),
        process(60, 50, 60, "dial"),
        process(61, 60, 60, "/opt/bin/llama-server"),
        process(70, 1, 70, "com.docker.backend"),
    ];
    let one = |pid| target(&processes, &[pid], 10);
    let group = |pid| Some(Target { pid, group: true });
    let only = |pid| Some(Target { pid, group: false });
    assert_eq!(one(42), group(40), "a command stops with its helpers");
    assert_eq!(one(30), only(30), "a local model shares Dial's own group");
    assert_eq!(one(51), group(51), "a server typed in the terminal panel");
    assert_eq!(one(61), only(61), "dial in a terminal keeps running");
    assert_eq!(one(70), None, "started outside Dial");
    for dial in [10, 20, 50] {
        assert_eq!(one(dial), None, "Dial, its engine and its terminals");
    }
    assert_eq!(target(&processes, &[42, 70], 10), None, "a shared port");
    assert_eq!(target(&processes, &[], 10), None);
    let named = |command| servers::program(command).unwrap();
    assert_eq!(named("node /x/vite.js --port 5173"), "node vite.js");
    assert_eq!(named("python3 -m http.server"), "python3");
    assert_eq!(named("/opt/bin/llama-server -m m.gguf"), "llama-server");
}

/// A real server three processes below this one, as a command run by an engine is.
#[cfg(unix)]
#[test]
fn stopping_a_listed_server_ends_its_command_and_refuses_a_stale_row() {
    use std::os::unix::process::CommandExt;
    use std::time::{Duration, Instant};
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    // `set -m` gives the inner command its own group, as Dial's shell has.
    let script = format!("set -m; sh -c 'python3 -c \"$SERVER\" {port}; true' & wait; sleep 30");
    let mut engine = std::process::Command::new("bash")
        .args(["-c", &script])
        // `python3 -m http.server` looks up the host name before it listens, which can take many
        // seconds on a machine without reverse DNS for loopback.
        .env(
            "SERVER",
            "import http.server, socketserver, sys; socketserver.TCPServer(('127.0.0.1', \
             int(sys.argv[1])), http.server.SimpleHTTPRequestHandler).serve_forever()",
        )
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    let listed = loop {
        if let Some(server) = servers::list(&[port]).pop() {
            break server;
        }
        assert!(Instant::now() < end, "the test server did not start");
        std::thread::sleep(Duration::from_millis(50));
    };
    let id = listed.stop.expect("a server this process started");
    let mut stale = serde_json::to_value(&id).unwrap();
    stale["start"] = "1".into();
    let refused = servers::stop(port, &serde_json::from_value(stale).unwrap());
    let kept = servers::answering(&[port]);
    let stopped = servers::stop(port, &id);
    let left = servers::answering(&[port]);
    let engine_runs = engine.try_wait().unwrap().is_none();
    let _ = dial_core::platform::process::kill_group(engine.id());
    let _ = engine.wait();
    assert!(refused.unwrap_err().contains("nothing was stopped"));
    assert_eq!(kept, [port]);
    assert_eq!(stopped, Ok(()));
    assert!(left.is_empty());
    assert!(engine_runs, "what started the command keeps running");
}

#[test]
fn offscreen_and_default_viewport_use_desktop_dimensions() {
    assert_eq!(DEFAULT_VIEWPORT, (1280.0, 800.0));
    assert_eq!((UNPLACED.width, UNPLACED.height), DEFAULT_VIEWPORT);
    let bounds = offscreen_bounds(1280.0, 800.0);
    assert!(bounds.x + bounds.width <= -10_000.0);
    assert_eq!((bounds.width, bounds.height), (1280.0, 800.0));
}
