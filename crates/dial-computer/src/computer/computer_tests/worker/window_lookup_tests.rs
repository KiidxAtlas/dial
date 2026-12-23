use super::*;

#[test]
fn listed_window_screenshot_targets_the_selected_id() {
    let (result, natives) = run_worker_with_natives(
        "const [w] = await desktop.windows({ title: 'clickup' });
         try { await w.screenshot(); } catch (e) { return [w.width, e.message]; }",
        brave,
        true,
    );
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(
        result["payload"]["returnValue"],
        json!([10, "capture refused"])
    );
    let capture = natives.iter().find(|n| n["method"] == "capture").unwrap();
    assert_eq!(capture["args"]["target"], "12086");
}

#[test]
fn capture_alias_uses_only_the_requested_screenshot_target() {
    let (result, natives) = run_worker_with_natives(
        "const errors = [];
         for (const target of [desktop, await desktop.display('active'), await desktop.window('12086')]) {
           try { await target.capture({silent: true}); } catch (e) { errors.push(e.message); }
         }
         return errors;",
        brave,
        true,
    );
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(
        result["payload"]["returnValue"],
        json!(vec!["capture refused"; 3])
    );
    let targets: Vec<_> = natives
        .iter()
        .filter(|n| n["method"] == "capture")
        .map(|n| n["args"]["target"].as_str().unwrap())
        .collect();
    assert_eq!(targets, ["desktop", "display:active", "12086"]);
}

#[test]
fn computer_explicit_id_resolves_beyond_a_truncated_listing() {
    let result = run_worker(
        "const listed = await desktop.windows();
         const text = await desktop.window('60');
         const num = await desktop.window(60);
         let diagnostic;
         try { await desktop.window({ title: 'missing' }); } catch (e) { diagnostic = e.message; }
         return { count: listed.length, isArray: Array.isArray(listed), ids: [text.id, num.id], diagnostic };",
        |listing| {
            let windows: Vec<Value> = (1..=60).map(|id| window(&id.to_string(), "fixture")).collect();
            if listing == 0 {
                json!(windows)
            } else {
                json!({"windows": &windows[..48], "truncated": true, "limit": 48})
            }
        },
    );
    assert_eq!(result["ok"], true, "{result}");
    let value = &result["payload"]["returnValue"];
    assert_eq!(value["count"], 48);
    assert_eq!(value["isArray"], true);
    assert_eq!(value["ids"], json!(["60", "60"]));
    let diagnostic = value["diagnostic"].as_str().unwrap();
    assert!(
        diagnostic.contains("truncated at 48 windows"),
        "{diagnostic}"
    );
    assert!(
        diagnostic.contains("lookup bypasses this listing cap"),
        "{diagnostic}"
    );
}

#[test]
fn computer_explicit_id_preserves_permission_failure_without_listing_fallback() {
    let result = run_worker(
        "try { await desktop.window('60'); } catch (e) { return e.message; }",
        |listing| {
            assert_eq!(listing, 0, "explicit lookup must not enumerate windows");
            json!({"name": "Error", "message": "macOS Screen Recording permission is not granted for this process"})
        },
    );
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(
        result["payload"]["returnValue"],
        "macOS Screen Recording permission is not granted for this process"
    );
}

#[test]
fn side_by_side_window_screenshot_names_exact_target_before_click() {
    let (result, natives) = run_worker_with_fixture(
        "const candidates = await desktop.windows({app: 'Brave'});
         const right = [...candidates].sort((a, b) => b.bounds.x - a.bounds.x)[0];
         const win = await desktop.window(right.id);
         const shot = await win.screenshot();
         if (shot.target === win.id) await win.click(4, 5);
         return [shot.target ?? null, shot.path];",
        |_| {
            let left = window("101", "Left document");
            let mut right = window("202", "Right document");
            right["x"] = json!(10);
            json!([left, right])
        },
        false,
        |message| {
            (message["method"] == "capture").then(|| {
                json!({
                    "target": message["args"]["target"], "data": "",
                    "width": 10, "height": 10, "sourceWidth": 10, "sourceHeight": 10,
                    "coordinateWidth": 10, "coordinateHeight": 10
                })
            })
        },
    );
    assert_eq!(result["ok"], true, "{result}");
    let returned = &result["payload"]["returnValue"];
    std::fs::remove_file(returned[1].as_str().unwrap()).unwrap();
    assert_eq!(returned[0], "202");
    let displays = result["payload"]["displays"].to_string();
    assert!(
        displays.contains("Right document") && displays.contains("Brave Browser"),
        "{displays}"
    );
    assert!(!displays.contains("Left document"), "{displays}");
    let actions: Vec<_> = natives
        .iter()
        .filter(|m| matches!(m["method"].as_str(), Some("capture" | "click")))
        .collect();
    // The click is followed by the automatic look at its result, on the same window.
    assert_eq!(actions.len(), 3);
    assert_eq!(actions[2]["method"], "capture");
    assert_eq!(actions[0]["method"], "capture");
    assert_eq!(actions[1]["method"], "click");
    assert!(actions.iter().all(|m| m["args"]["target"] == "202"));
    assert_eq!(actions[1]["args"]["x"], 4);
    assert_eq!(actions[1]["args"]["y"], 5);
}

#[test]
fn binding_survives_renames_but_never_redirects_to_a_new_owner_or_session() {
    let lookups = std::cell::Cell::new(0);
    let (result, natives) = run_worker_sequence(
        "return (await desktop.window({title:'ClickUp'})).binding;",
        &[
            ("t", "const w = await desktop.window({binding:previous});
             assert(w.title === 'Renamed' && w.binding === previous);
             for (let i = 0; i < 4; i++) {
               let code;
               try { await (await desktop.window({binding:previous})).raise(); } catch(e) { code = e.code; }
               assert(code === 'window_mismatch', code);
             }
             return previous;"),
            ("different", "try { await desktop.window({binding:previous}); } catch (e) { return e.code; }"),
        ],
        brave,
        false,
        |message| {
            if message["method"] != "getWindow" {
                return None;
            }
            assert_eq!(message["args"]["id"], "12086");
            let mut current = window("12086", "Renamed");
            let n = lookups.get();
            lookups.set(n + 1);
            match n {
                0 => {}
                1 => current["pid"] = json!(2),
                2 => current["pid"] = Value::Null,
                3 => current["app"] = json!("Brave Browser Beta"),
                4 => current["id"] = json!("12088"),
                _ => panic!("cross-session binding reached native lookup"),
            }
            Some(current)
        },
    );
    assert_eq!(
        result["payload"]["returnValue"], "stale_binding",
        "{result}"
    );
    assert_eq!(lookups.get(), 5);
    assert!(!natives.iter().any(|m| m["method"] == "raiseWindow"));
}

#[test]
fn discovery_filters_and_recovery_distinguish_partial_visibility_from_unique_identity() {
    let result = run_worker(
        "const [w] = await desktop.windows({pid:1, focused:false});
         const errors = [];
         for (const filter of [{app:'brave'}, {title:'missing'}, {title:'Renamed'}, {binding:w.binding}]) {
           try { await desktop.window(filter); } catch (e) {
             errors.push([e.code, e.recovery.candidates?.map(w=>w.id) ?? null]);
           }
         }
         const exact = await desktop.window({id:'a', pid:1});
         return [w.id, exact.id, errors];",
        |listing| {
            let mut second = window("b", "Other");
            second["pid"] = Value::Null;
            let mut third = window("c", "Focused");
            third["focused"] = json!(true);
            let windows = [window("a", "Renamed"), second, third];
            if listing == 4 {
                json!({"windows": windows, "truncated": true, "limit": 3})
            } else {
                json!(windows)
            }
        },
    );
    assert_eq!(
        result["payload"]["returnValue"],
        json!([
            "a",
            "a",
            [
                ["ambiguous_window", ["a", "b", "c"]],
                ["window_not_found", []],
                ["window_listing_truncated", ["a"]]
            ]
        ]),
        "{result}"
    );
}
