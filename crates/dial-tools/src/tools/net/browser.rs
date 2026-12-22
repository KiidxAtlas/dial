//! Real Chromium automation through an operator-installed Playwright adapter.
//! Chromium has no OS network permission: all HTTP requests cross the guarded Rust bridge.
use crate::config::tools::browser::BrowserConfig;

use super::web::{fetch::parse_url, guard::blocked_reason};
use crate::config::types::{Config, SandboxMode};
use crate::platform::procinfo::{ProcId, SIGKILL};
use crate::runtime::json_transport::{JsonProcess, execution_deadline};
use crate::setup::deps;
use crate::tools::exec::kernel::{deadline, remaining_timeout, resolve_operator_executable};
#[cfg(target_os = "macos")]
use crate::tools::exec::sandbox::{Sandbox, profile as sandbox_profile};
use crate::tools::integrations::ext::{InstallProgress, Tool, ToolContext, ToolEvent};
use crate::tools::{ToolOutput, tool_schema};
use base64::{Engine, engine::general_purpose::STANDARD};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicI32, Ordering},
};
use std::time::{Duration, Instant};
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::NextTimeout;

mod actions;
mod page;
use page::{capture, emulation, init_scripts, network, observe, orphans};
mod profile;
mod requests;
mod routes;
mod run;
mod runtime;
pub(crate) use runtime::{
    Update as RuntimeUpdate, UpdateState as RuntimeUpdateState,
    update_state as runtime_update_state,
};
mod session;
#[cfg(target_os = "linux")]
use session::bwrap;
use session::{attach, cmux, discover, external};
mod state;
mod stealth;
mod webmcp;
mod ws;

const BROWSER_DRIVER: &str = include_str!("browser/driver.cjs");
const BROWSER_RUN: &str = include_str!("browser/run.cjs");
const BROWSER_SITE: &str = include_str!("browser/site.cjs");
const BROWSER_CAPTURE: &str = include_str!("browser/capture.cjs");
const BROWSER_WEBMCP: &str = include_str!("browser/webmcp.cjs");
/// Driver program for `node -e`. The run/call module is inlined as an IIFE because `-e` has no `require` base.
fn driver_source() -> String {
    format!(
        "'use strict';const runModule=(function(){{const module={{exports:{{}}}};{BROWSER_RUN}\n;return module.exports}})();\nconst pageActions=(function(){{const module={{exports:{{}}}};{PAGE_ACTIONS}\n;return module.exports}})();\nconst siteModule=(function(){{const module={{exports:{{}}}};{BROWSER_SITE}\n;return module.exports}})();\nconst captureModule=(function(){{const module={{exports:{{}}}};{BROWSER_CAPTURE}\n;return module.exports}})();\nconst webmcpModule=(function(){{const module={{exports:{{}}}};{BROWSER_WEBMCP}\n;return module.exports}})();\n{BROWSER_DRIVER}",
        PAGE_ACTIONS = actions::SOURCE
    )
}
const MAX_BODY: usize = 4 * 1024 * 1024;
// Large page bundles need more room than ordinary HTTP responses. Leave space for base64,
// response headers and the callback envelope in the shared JSON transport frame.
const MAX_SCRIPT_BODY: usize = 8 * 1024 * 1024;
const _: () = assert!(
    MAX_SCRIPT_BODY.div_ceil(3) * 4 + 1024 * 1024 < crate::runtime::json_transport::MAX_FRAME
);
const PREFLIGHT: &str = r#"const readline=require('node:readline');readline.createInterface({input:process.stdin}).on('line',line=>{const r=JSON.parse(line);try{const entry=r.entry || require.resolve(process.env.DIAL_PLAYWRIGHT);const result={entry,node:process.execPath};if(r.entry)result.executable=require(entry).chromium.executablePath();process.stdout.write(JSON.stringify({id:r.id,result})+'\n')}catch(e){process.stdout.write(JSON.stringify({id:r.id,error:'Playwright failed to load (built-in runtime, or browser.playwright_module override which must be Playwright-core >=1.48): '+e.message})+'\n')}});"#;

pub fn tools(config: &Config) -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(BrowserTool {
        config: config.browser.clone(),
        session: Arc::default(),
        external: Mutex::new(None),
        pid: Arc::new(AtomicI32::new(0)),
        interrupt: Arc::new(AtomicBool::new(false)),
    })]
}

/// An already-installed Chromium for offline page rendering: the configured executable, else a
/// cached Playwright build or a system Chrome/Chromium/Edge. Inspects files only; never installs.
pub(crate) fn installed_chromium(config: &BrowserConfig, workspace: &Path) -> Option<PathBuf> {
    let browsers = runtime::cached()
        .map(|runtime| runtime.browsers)
        .unwrap_or_default();
    discover::installed_chromium(config, workspace, None, &browsers)
}

fn browser_node(
    config: &BrowserConfig,
    workspace: &Path,
    env: &deps::Env,
    install: Option<&AtomicBool>,
    progress: &mut dyn FnMut(&str),
) -> Result<PathBuf, String> {
    // Keep verified release payloads (including Windows' isolated driver) and
    // explicit operator executables on their existing trusted launch path.
    if config.node != "node" || deps::bundled_node::available() {
        return resolve_operator_executable(workspace, &config.node, "browser.node");
    }
    if let Some(cancel) = install.filter(|_| installation_allowed(config)) {
        return deps::ensure_managed_node_with_progress(env, cancel, progress);
    }
    deps::recipe("node")
        .and_then(|recipe| deps::locate(recipe, env))
        .ok_or_else(|| "browser.node needs a compatible Node.js; review /setup node".into())
}

/// Returns an installed Chromium, auto-provisioning Playwright Chromium when allowed by `config`
/// and no system or cached Chromium is already present.
pub(crate) fn ensure_chromium(
    config: &BrowserConfig,
    workspace: &Path,
    cancel: &AtomicBool,
) -> Option<PathBuf> {
    if let Some(found) = installed_chromium(config, workspace) {
        return Some(found);
    }
    if !installation_allowed(config)
        || config.chromium_executable.is_some()
        || !config.playwright_module.trim().is_empty()
    {
        return None;
    }
    let user_dir = crate::config::paths::user_dir().ok()?;
    let env = deps::Env::current(&user_dir).outside_workspace(workspace);
    let node = browser_node(config, workspace, &env, Some(cancel), &mut |_| {}).ok()?;
    let runtime = runtime::provision(cancel, true, || {
        if let Some(path) = browser_bun(workspace, &env)? {
            return Ok(path);
        }
        crate::setup::deps::run::install("bun", &env, cancel, &mut |_| {})
            .map_err(|e| format!("installing Bun for browser runtime: {e:#}"))
    })
    .ok()?;
    let _ = runtime::install_chromium(&node, &runtime, cancel);
    installed_chromium(config, workspace)
}

/// No-install benchmark preflight. Checks the launcher and installed files, not a working
/// browser/service connection; actual runtime failures remain failures, never mocked successes.
pub fn prerequisites(config: &BrowserConfig, workspace: &Path) -> Result<(), String> {
    let env =
        deps::Env::current(&crate::config::types::default_user_dir()).outside_workspace(workspace);
    browser_node(config, workspace, &env, None, &mut |_| {})?;
    let runtime = runtime::cached()?;
    if !config.playwright_module.trim().is_empty() {
        let entry = Path::new(&config.playwright_module)
            .canonicalize()
            .map_err(
                |_| "browser prerequisite unavailable: Playwright override is not installed",
            )?;
        if !entry.is_file() || entry.starts_with(workspace) {
            return Err("browser prerequisite unavailable: Playwright override must be an installed external file".into());
        }
    }
    discover::installed_chromium(config, workspace, None, &runtime.browsers)
        .ok_or("browser prerequisite unavailable: external Chromium is not installed; benchmark installation is disabled")?;
    Ok(())
}

fn installation_allowed(config: &BrowserConfig) -> bool {
    config.allow_install
}

fn browser_bun(workspace: &Path, env: &deps::Env) -> Result<Option<PathBuf>, String> {
    match runtime::bun_source(std::env::var_os("DIAL_BUN"), env) {
        runtime::BunSource::Ready(path) => {
            let program = path
                .to_str()
                .ok_or("Bun executable path is not valid UTF-8")?;
            resolve_operator_executable(workspace, program, "DIAL_BUN").map(Some)
        }
        runtime::BunSource::Install => Ok(None),
    }
}

/// Bun for installing the pinned browser dependencies. A missing Bun is installed with the
/// `bun` setup recipe into Dial's tools directory (never with sudo), gated like any other
/// native effect of this browser call; a refusal or failure names the manual command.
fn provision_bun(
    ctx: &ToolContext,
    env: &deps::Env,
    interrupt: &AtomicBool,
    progress: InstallProgress<'_>,
) -> Result<PathBuf, String> {
    if let Some(path) = browser_bun(ctx.workspace.root(), env)? {
        return Ok(path);
    }
    ctx.authorize_mutation("browser", &[], true)
        .map_err(|error| runtime::bun_unavailable(&error))?;
    deps::run::install_with_requirements("bun", env, interrupt, &mut progress.lines("Bun"))
        .map_err(|error| runtime::bun_unavailable(&format!("automatic install failed: {error:#}")))
}
struct BrowserTool {
    config: BrowserConfig,
    session: Arc<SessionSlot>,
    pid: Arc<AtomicI32>,
    interrupt: Arc<AtomicBool>,
    external: Mutex<Option<external::Session>>,
}
#[derive(Default)]
struct SessionSlot {
    current: Mutex<Option<BrowserSession>>,
    idle_error: Mutex<Option<String>>,
}

impl SessionSlot {
    fn watch(self: &Arc<Self>, session: &mut BrowserSession, idle: Duration) -> Result<(), String> {
        // Dropping the session disconnects the timer immediately. Never hold a
        // strong reference to the tool or its process while asleep.
        let (cancel, timer) = std::sync::mpsc::channel::<()>();
        session.idle_cancel = Some(cancel);
        let owner = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("browser-idle".into())
            .spawn(move || {
                let mut delay = idle;
                while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
                    timer.recv_timeout(delay)
                {
                    let Some(owner) = owner.upgrade() else { break };
                    // Requests hold this lock through the exchange. Check again
                    // after acquiring it: shutdown or replacement may have won.
                    let mut slot = owner.current.lock();
                    if timer.try_recv() != Err(std::sync::mpsc::TryRecvError::Empty) {
                        break;
                    }
                    let Some(current) = slot.as_ref() else { break };
                    delay = idle.saturating_sub(current.last_used.elapsed());
                    if delay.is_zero() {
                        *owner.idle_error.lock() = retire(&mut slot).err();
                        break;
                    }
                }
            })
            .map_err(|error| format!("cannot start browser idle timer: {error}"))?;
        Ok(())
    }
}

struct BrowserSession {
    process: JsonProcess,
    _state: tempfile::TempDir,
    #[cfg(windows)]
    _node_dir: Option<tempfile::TempDir>,
    allowed_hosts: Vec<String>,
    last_used: Instant,
    idle_cancel: Option<std::sync::mpsc::Sender<()>>,
    /// Storage-state profile file saved on shutdown and idle reap.
    profile: Option<PathBuf>,
    /// Orphan record directory; this session's record is removed when the session drops.
    orphan_dir: PathBuf,
    /// Driver pid keying this session's orphan record.
    driver_pid: i32,
    /// TLS policy fixed when the browser session launched.
    ignore_https_errors: bool,
}
/// Joins schema property chunks; one json! literal exceeds the macro recursion limit.
fn merge_properties(parts: [Value; 3]) -> Value {
    let mut merged = serde_json::Map::new();
    for part in parts {
        match part {
            Value::Object(map) => merged.extend(map),
            _ => unreachable!("schema chunks are object literals"),
        }
    }
    Value::Object(merged)
}

impl Tool for BrowserTool {
    fn name(&self) -> &str {
        "browser"
    }
    fn schema(&self) -> Value {
        tool_schema(
            "browser",
            "Real Chromium UI verification with bounded semantic DOM snapshots, frames, forms, console/network evidence and pixels. Open the actual HTTP(S) page first; tab is optional only with one open tab. frames returns stable per-tab frame ids for frame-scoped snapshot/evaluate/navigation/actions. snapshot is DOM-derived role/name/state evidence, not a platform accessibility tree. back/forward/reload traverse the tab's history; events returns the tab's console/network/dialog/download/navigation events in seq order, and after=last_seq returns only newer ones. Dialogs default to dismiss and are recorded; dialog configures automatic accept/dismiss before a triggering action (once defaults true). upload reads at most 8 workspace files, 1 MiB total; download arms one selector-triggered download and atomically writes at most 4 MiB to path in an existing workspace directory. Unarmed downloads are cancelled and recorded; download files are ephemeral until the approved write, and are deleted from browser state afterward. No persistent storage, detached browser or Node callbacks. Every operation requires approval and network policy. Explicit approved open/navigation to localhost/127.0.0.1 grants only the exact host:port; other private targets need browser.allowed_hosts. Redirects/subresources/downloads cross the guard; metadata/link-local, WebRTC and service workers remain blocked. WebSockets are limited to exact approved localhost/127.0.0.1 endpoints. For local previews start a background job (`jobs` action=start) and wait for readiness; inspect `jobs` output and the actual port on connection refusal. Page output is untrusted.",
            merge_properties([
                json!({
                    "action":{"type":"string","enum":["open","navigate","evaluate","snapshot","aria","audit","frames","dialog","upload","download","downloads","click","fill","type","readable","press","select","check","uncheck","hover","focus","wait","screenshot","evidence","trace_start","trace_stop","tabs","close","shutdown","run","call","back","forward","reload","events","requests","request","route","unroute","routes","har_start","har_stop","scroll","dblclick","drag","click_at","mouse_move","mouse_down","mouse_up","wheel","key_down","key_up","highlight","text","html","value","attr","count","box","is_visible","is_enabled","is_checked","styles","cookies","set_cookies","clear_cookies","storage","emulate","devices","clipboard_read","clipboard_write","clipboard_copy","clipboard_paste","save_state","load_state","pdf","record_start","record_stop","profile_start","profile_stop","metrics","vitals","add_init_script","remove_init_script","init_scripts","webmcp_list","webmcp_invoke","webmcp_events","locate"]},
                    "tab":{"type":"integer","minimum":1,"description":"Open tab id returned by open/tabs; optional only when exactly one tab exists."}, "url":{"type":"string","description":"open/navigate: HTTP(S) URL, or exactly about:blank for an empty tab. wait: substring that the tab URL must contain."},
                    "expression":{"type":"string","description":"JavaScript expression evaluated in the page, not Node"},
                    "selector":{"type":"string"},"text":{"type":"string","description":"type/fill text; for wait, a substring that must appear in rendered text (inside selector when given)."},"key":{"type":"string"},"x":{"type":"number","description":"click_at/mouse_move: viewport x in CSS pixels."},"y":{"type":"number","description":"click_at/mouse_move: viewport y in CSS pixels."},"dx":{"type":"number","description":"scroll/wheel: horizontal pixels."},"dy":{"type":"number","description":"scroll/wheel: vertical pixels."},"target":{"type":"string","description":"drag: destination selector."},"button":{"type":"string","enum":["left","right","middle"]},"duration":{"type":"integer","minimum":0,"maximum":10000,"description":"highlight: overlay lifetime in ms, default 2000. wait: pause for this many ms (a plain sleep, max 10000), with no other wait condition."},"name":{"type":"string","description":"attr: attribute name."},"props":{"type":"array","maxItems":32,"items":{"type":"string"},"description":"styles: computed CSS property names; defaults to common layout and text properties."},"response":{"type":"string","description":"wait: substring of a response URL to wait for."},
                    "code":{"type":"string","description":"run: async JavaScript function body in the page realm with DOM globals, assert(condition, message), and sleep(ms). Use return for the result. No Playwright page or Node bindings; CSP unsafe-eval may block it."},
                    "fn":{"type":"string","description":"run: arrow-function source executed in the page instead of code."},
                    "args":{"type":"array","maxItems":32,"description":"run: arguments passed to fn."},
                    "chain":{"type":"array","minItems":1,"maxItems":8,"description":"call: ordered page-helper steps, each {method, args}."},
                    "state":{"type":"string","enum":["visible","hidden","attached","detached"]},
                    "frame":{"type":"integer","minimum":1,"description":"Frame id from frames; defaults to main frame. Applies to DOM actions, evaluate, snapshot, navigate, upload and download selector."},
                    "max_nodes":{"type":"integer","minimum":1,"maximum":1000,"description":"snapshot node limit, default 300; output capped at 20000 characters."},
                    "values":{"type":"array","items":{"type":"string"},"maxItems":32,"description":"select option values; text remains supported for a single value."},
                    "files":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":8,"description":"upload workspace paths; selector must identify a file input."},
                    "path":{"type":"string","description":"download destination within workspace; parent directory must already exist."},
                    "dialog_mode":{"type":"string","enum":["accept","dismiss"],"description":"dialog policy for the next dialog, or all dialogs with once=false; prompt reply uses text."},
                    "once":{"type":"boolean","description":"dialog policy applies once by default."},
                    "after":{"type":"integer","minimum":0,"description":"events: return tab events (console, network, dialogs, downloads, navigation) with seq greater than this; default 0."},
                    "observe":observe::schema(),
                    "full_page":{"type":"boolean"}, "timeout":{"type":"integer","minimum":0,"maximum":3600},
                }),
                json!({
                    "format":{"type":"string","enum":["png","jpeg"],"description":"screenshot: image format, default png."},
                    "quality":{"type":"integer","minimum":1,"maximum":100,"description":"screenshot: JPEG quality; requires format jpeg."},
                    "annotate":{"type":"boolean","description":"screenshot: overlay numbered boxes on interactive elements; the label-to-selector list is returned."},
                    "if_changed":{"type":"boolean","description":"screenshot: return no image when identical to the previous capture of this tab with the same options."},
                    "record_restart":{"type":"boolean","description":"record_start: replace a recording already in progress."},
                    "request_id":{"type":"integer","minimum":1,"description":"request: id from requests."},
                    "filter":{"type":"string","maxLength":2048,"description":"requests: keep records whose URL contains this text."},
                    "resource_type":{"type":"string","maxLength":32,"description":"requests/route: resource type such as document, xhr, fetch, image or script."},
                    "method":{"type":"string","maxLength":16,"description":"requests: filter by HTTP method (e.g. GET, POST)."},
                    "limit":{"type":"integer","minimum":1,"maximum":200,"description":"requests: most recent records returned, default 50."},
                    "content":{"type":"string","enum":["text","all","none"],"description":"har_start: response bodies embedded in the HAR; text (default) embeds textual bodies only."},
                    "pattern":{"type":"string","maxLength":512,"description":"route/unroute: glob over the full URL; * stays within one path segment, ** crosses segments. Routes apply only to URLs the allowed-host guard permits."},
                    "route_action":{"type":"string","enum":["abort","fulfill","continue"],"description":"route: abort fails the request, fulfill answers it with status/headers/content_type/body, continue passes it through. Defaults to fulfill when response fields are given, else continue."},
                    "status":{"type":"integer","minimum":100,"maximum":599,"description":"route fulfill: response status, default 200."},
                    "headers":{"type":"object","additionalProperties":{"type":"string"},"description":"route fulfill: response headers."},
                    "content_type":{"type":"string","description":"route fulfill: response Content-Type."},
                    "body":{"description":"route fulfill: response body as a string, or a JSON value serialized as application/json. At most 64 KiB."},
                "source":{"type":"string","maxLength":65536,"description":"add_init_script: inline script text run before page scripts on every document. Use path for a workspace file instead. At most 64 KiB."},
                "script_id":{"type":"string","maxLength":64,"description":"remove_init_script: id returned by add_init_script."},
                "params":{"type":"object","description":"webmcp_invoke: arguments object passed to the page tool."},
                "since":{"type":"integer","minimum":0,"description":"webmcp_events: return only events after this cursor."},
                "clear":{"type":"boolean","description":"webmcp_events: clear buffered events after reading."},
                }),
                json!({
                    "viewport":{"type":"object","description":"open/emulate: {width,height,scale?} in CSS pixels, width and height 1-7680, scale 0.1-4. open applies it to the new tab; emulate to the current tab."},
                    "user_agent":{"type":"string","maxLength":512,"description":"open/emulate: user agent override."},
                    "ignore_https_errors":{"type":"boolean","description":"open: accept invalid TLS certificates. Fixed for the browser session: set on the first open or shut down first. Not supported with an attached browser."},
                    "device":{"type":"string","description":"emulate: Playwright device preset name from action=devices."},
                    "geolocation":{"description":"emulate: {latitude,longitude,accuracy?} for the whole context, or null to clear."},
                    "timezone":{"type":"string","maxLength":64,"description":"emulate: IANA timezone id; empty string resets."},
                    "locale":{"type":"string","maxLength":35,"description":"emulate: BCP 47 locale; empty string resets."},
                    "color_scheme":{"type":"string","enum":["light","dark","no-preference"],"description":"emulate: prefers-color-scheme for the current tab."},
                    "reduced_motion":{"type":"string","enum":["reduce","no-preference"],"description":"emulate: prefers-reduced-motion for the current tab."},
                    "offline":{"type":"boolean","description":"emulate: take the whole browser context offline."},
                    "urls":{"type":"array","maxItems":8,"items":{"type":"string"},"description":"cookies: only cookies that would be sent to these HTTP(S) URLs."},
                    "domain":{"type":"string","maxLength":253,"description":"cookies: only cookies whose domain covers this hostname."},
                    "include_values":{"type":"boolean","description":"cookies: include cookie values; redacted by default."},
                    "cookies":{"type":"array","minItems":1,"maxItems":32,"description":"set_cookies: cookies, each with exactly one of url or domain.","items":{"type":"object","additionalProperties":false,"required":["name","value"],"properties":{"name":{"type":"string"},"value":{"type":"string"},"url":{"type":"string"},"domain":{"type":"string"},"path":{"type":"string"},"expires":{"type":"number","description":"Unix seconds, or -1 for a session cookie."},"httpOnly":{"type":"boolean"},"secure":{"type":"boolean"},"sameSite":{"type":"string","enum":["Strict","Lax","None"]}}}},
                    "names":{"type":"array","minItems":1,"maxItems":32,"items":{"type":"string"},"description":"clear_cookies: cookie names to clear; omit to clear all cookies."},
                    "area":{"type":"string","enum":["local","session"],"description":"storage: web storage area of the current origin."},
                    "operation":{"type":"string","enum":["get","set","clear"],"description":"storage: get reads entries, set writes key/value, clear empties the area."},
                    "value":{"type":"string","maxLength":65536,"description":"storage set: value to store."},
                    "description":{"type":"string","maxLength":500,"description":"locate: element to find in a viewport screenshot, e.g. \"the blue Sign in button\". Needs a grounding model (/setup grounding); returns viewport x/y in CSS pixels for click_at. Prefer selectors when the DOM exposes the element."},
                }),
            ]),
            &["action"],
        )
    }
    fn readiness(&self, config: &Config) -> crate::tools::surface::catalog::Readiness {
        match super::web::network_disabled(&config.sandbox) {
            Some(reason) => crate::tools::surface::catalog::Readiness::MissingPrerequisite {
                reason: format!("network access is disabled ({reason})"),
            },
            None => crate::tools::surface::catalog::Readiness::ApprovalRequired {
                reason: "browser automation requires approval".into(),
            },
        }
    }
    fn needs_approval(&self, _: &Value) -> bool {
        true
    }
    fn may_modify_workspace(&self, args: &Value) -> bool {
        args.get("action").and_then(Value::as_str) == Some("download")
    }
    fn manages_workspace_serialization(&self) -> bool {
        true
    }
    fn fork_session(&self) -> Option<Arc<dyn Tool>> {
        Some(Arc::new(Self {
            config: self.config.clone(),
            session: Arc::default(),
            external: Mutex::new(None),
            pid: Arc::new(AtomicI32::new(0)),
            interrupt: Arc::new(AtomicBool::new(false)),
        }))
    }
    fn cancel_operation(&self) {
        self.interrupt.store(true, Ordering::Release);
        let pid = self.pid.load(Ordering::Acquire);
        if pid > 0 {
            let _ = crate::platform::process::kill_group(pid as u32);
        }
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> ToolOutput {
        self.call_streaming(ctx, args, &|_| {}, &self.interrupt)
    }

    fn call_streaming(
        &self,
        ctx: &ToolContext,
        args: &Value,
        on_event: &(dyn Fn(ToolEvent) + Sync),
        _cancel: &AtomicBool,
    ) -> ToolOutput {
        // Browser operations already share self.interrupt with cancel_operation and the driver.
        let progress = InstallProgress {
            name: self.name(),
            emit: on_event,
        };
        match self.run(ctx, args, progress) {
            Ok(v) => {
                let captures = capture::native_receipt(args, &v).into_iter().collect();
                ToolOutput::structured(v).with_captures(captures)
            }
            Err(e) => ToolOutput::err(crate::tools::surface::action_contract::append_contract(
                "browser",
                &self.schema(),
                args,
                BROWSER_CONTRACTS,
                e,
            )),
        }
    }
}

const BROWSER_CONTRACTS: &[crate::tools::surface::action_contract::ActionContract] = &[
    crate::tools::surface::action_contract::ActionContract {
        action: "open",
        required: &["url"],
        optional: &["viewport", "user_agent", "ignore_https_errors", "timeout"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "navigate",
        required: &["url"],
        optional: &["tab", "frame", "timeout", "observe"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "click",
        required: &["selector"],
        optional: &["tab", "frame", "button", "timeout", "observe"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "fill",
        required: &["selector", "text"],
        optional: &["tab", "frame", "timeout", "observe"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "type",
        required: &["selector", "text"],
        optional: &["tab", "frame", "timeout", "observe"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "press",
        required: &["key"],
        optional: &["selector", "tab", "frame", "timeout", "observe"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "select",
        required: &["selector"],
        optional: &["values", "text", "tab", "frame", "timeout"],
        note: "pass values or text",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "wait",
        required: &[],
        optional: &[
            "selector", "state", "text", "url", "response", "duration", "tab", "frame", "timeout",
        ],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "screenshot",
        required: &[],
        optional: &[
            "selector",
            "full_page",
            "format",
            "quality",
            "annotate",
            "if_changed",
            "tab",
            "frame",
        ],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "evaluate",
        required: &["expression"],
        optional: &["tab", "frame", "timeout"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "run",
        required: &[],
        optional: &["code", "fn", "args", "tab", "frame", "timeout"],
        note: "pass code or fn",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "call",
        required: &["chain"],
        optional: &["tab", "frame", "timeout"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "snapshot",
        required: &[],
        optional: &["max_nodes", "tab", "frame"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "upload",
        required: &["selector", "files"],
        optional: &["tab", "frame", "timeout"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "download",
        required: &["selector", "path"],
        optional: &["tab", "frame", "timeout"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "drag",
        required: &["selector", "target"],
        optional: &["tab", "frame", "timeout"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "click_at",
        required: &["x", "y"],
        optional: &["button", "tab", "observe"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "scroll",
        required: &[],
        optional: &["dx", "dy", "selector", "tab", "frame"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "attr",
        required: &["selector", "name"],
        optional: &["tab", "frame"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "storage",
        required: &["area", "operation"],
        optional: &["name", "value", "tab"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "set_cookies",
        required: &["cookies"],
        optional: &["tab"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "route",
        required: &["pattern"],
        optional: &[
            "route_action",
            "status",
            "headers",
            "content_type",
            "body",
            "resource_type",
            "tab",
        ],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "locate",
        required: &["description"],
        optional: &["tab"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "dialog",
        required: &["dialog_mode"],
        optional: &["text", "once", "tab"],
        note: "",
    },
];
impl BrowserTool {
    fn run(
        &self,
        ctx: &ToolContext,
        args: &Value,
        progress: InstallProgress<'_>,
    ) -> Result<Value, String> {
        let mut notes = Vec::new();
        let mut value = self.run_action(ctx, args, &mut notes, progress)?;
        if !notes.is_empty()
            && let Some(object) = value.as_object_mut()
        {
            object.insert("notes".into(), json!(notes));
        }
        Ok(value)
    }

    fn run_action(
        &self,
        ctx: &ToolContext,
        args: &Value,
        notes: &mut Vec<String>,
        progress: InstallProgress<'_>,
    ) -> Result<Value, String> {
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .ok_or("action is required")?;
        observe::validate(action, args)?;
        let timeout = deadline(args, self.config.timeout_secs)?;
        let end = execution_deadline(timeout);
        // Never erase cancellation between active-tool registration and call entry.
        if self.interrupt.swap(false, Ordering::AcqRel) {
            return Err("browser operation cancelled before startup".into());
        }
        let mut slot = loop {
            if self.interrupt.load(Ordering::Acquire) {
                return Err("browser operation cancelled while waiting for its session".into());
            }
            remaining_timeout(end)?;
            if let Some(slot) = self.session.current.try_lock() {
                break slot;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let idle_error = self.session.idle_error.lock().take();
        if action == "shutdown" {
            retire(&mut slot)?;
            *self.external.lock() = None;
            if let Some(error) = idle_error {
                return Err(format!(
                    "browser profile was not saved on idle close: {error}"
                ));
            }
            return Ok(json!({"closed":true}));
        }
        if let Some(error) = idle_error {
            notes.push(format!(
                "browser profile was not saved on idle close: {error}"
            ));
        }
        if ctx.config.sandbox.mode == SandboxMode::Strict
            || (ctx.config.sandbox.mode == SandboxMode::Dev && !ctx.config.sandbox.allow_network)
        {
            return Err(
                "browser is unavailable: network access is disabled by sandbox policy".into(),
            );
        }
        actions::validate(action, args)?;
        capture::validate(action, args)?;
        if action == "locate" && !crate::tools::vision::grounding::configured(ctx.config) {
            return Err(
                "locate needs a grounding model: run `/setup grounding` or set `vision.grounding`"
                    .into(),
            );
        }
        if !actions::is_page_action(action, args)
            && !capture::is_action(action)
            && !matches!(
                action,
                "open"
                    | "navigate"
                    | "evaluate"
                    | "snapshot"
                    | "aria"
                    | "audit"
                    | "trace_start"
                    | "trace_stop"
                    | "frames"
                    | "dialog"
                    | "upload"
                    | "download"
                    | "downloads"
                    | "check"
                    | "uncheck"
                    | "hover"
                    | "focus"
                    | "click"
                    | "fill"
                    | "type"
                    | "readable"
                    | "press"
                    | "select"
                    | "wait"
                    | "screenshot"
                    | "locate"
                    | "evidence"
                    | "tabs"
                    | "close"
                    | "run"
                    | "call"
                    | "back"
                    | "forward"
                    | "reload"
                    | "events"
                    | "requests"
                    | "request"
                    | "route"
                    | "unroute"
                    | "routes"
                    | "har_start"
                    | "har_stop"
                    | "add_init_script"
                    | "remove_init_script"
                    | "init_scripts"
                    | "webmcp_list"
                    | "webmcp_invoke"
                    | "webmcp_events"
                    | "cookies"
                    | "set_cookies"
                    | "clear_cookies"
                    | "storage"
                    | "emulate"
                    | "devices"
                    | "clipboard_read"
                    | "clipboard_write"
                    | "clipboard_copy"
                    | "clipboard_paste"
                    | "save_state"
                    | "load_state"
            )
        {
            return Err(format!("unsupported browser action {action:?}"));
        }
        if matches!(action, "open" | "navigate") {
            let url = args
                .get("url")
                .and_then(Value::as_str)
                .ok_or("open/navigate requires URL")?;
            if url != "about:blank" {
                parse_url(url)?;
            }
        }
        let open_options = if action == "open" {
            Some(emulation::parse_open(args)?)
        } else {
            None
        };
        let requested_tls = open_options
            .as_ref()
            .and_then(|options| options.ignore_https_errors);
        if let (Some(requested), Some(session)) = (requested_tls, slot.as_ref())
            && requested != session.ignore_https_errors
        {
            return Err(
                "ignore_https_errors is fixed when the browser session starts; run action=shutdown, then open again"
                    .into(),
            );
        }
        let external_result = {
            let mut external = self.external.lock();
            if external.is_none() {
                *external = external::select(&self.config, |key| std::env::var(key).ok());
            }
            external.as_mut().map(|backend| {
                if args.get("observe").is_some() {
                    Err("observe is not supported by the cmux browser backend".into())
                } else {
                    backend.run(action, args)
                }
            })
        };
        if let Some(result) = external_result {
            return result;
        }
        let driver_request = match action {
            "run" => Some(run::parse_run(args)?.to_driver_json()),
            "call" => Some(run::parse_call(args)?.to_driver_json()),
            "requests" | "request" | "har_start" | "har_stop" => {
                Some(requests::parse(action, args)?)
            }
            "route" | "unroute" | "routes" => Some(routes::parse(action, args)?),
            "add_init_script" | "remove_init_script" | "init_scripts" => {
                Some(init_scripts::parse(action, args, |input| {
                    ctx.workspace.resolve(input)
                })?)
            }
            "webmcp_list" | "webmcp_invoke" | "webmcp_events" => Some(webmcp::parse(action, args)?),
            "open" => open_options
                .as_ref()
                .and_then(|options| options.tab.as_ref())
                .map(|tab| json!({"emulation": tab})),
            "emulate" => Some(json!({"emulation": emulation::parse_emulate(args)?})),
            "devices" => Some(json!({"devices": emulation::DEVICE_NAMES})),
            "cookies" | "set_cookies" | "clear_cookies" | "storage" | "clipboard_read"
            | "clipboard_write" | "clipboard_copy" | "clipboard_paste" | "save_state"
            | "load_state" => state::prepare(action, args, &ctx.config.state_dir)?,
            _ => None,
        };
        if args.to_string().len() > 64 * 1024 {
            return Err("browser arguments exceed 64 KiB".into());
        }
        // Transfers use Workspace confinement and observers, never model-supplied Node paths.
        let _workspace_operation = if matches!(action, "upload" | "download") {
            Some(loop {
                if self.interrupt.load(Ordering::Acquire) {
                    slot.take();
                    return Err(
                        "browser file transfer cancelled while waiting for workspace".into(),
                    );
                }
                remaining_timeout(end)?;
                if let Some(operation) = ctx.workspace.try_serial_operation() {
                    break operation;
                }
                std::thread::sleep(Duration::from_millis(10));
            })
        } else {
            None
        };
        let download_path = if action == "download" {
            let input = args["path"].as_str().ok_or("download requires path")?;
            let path = ctx.workspace.resolve(input)?;
            if path.is_dir() || path == ctx.workspace.root() {
                return Err("download path must be a file".into());
            }
            if !path.parent().is_some_and(Path::is_dir) {
                return Err("download parent directory must already exist".into());
            }
            ctx.authorize_mutation("browser", std::slice::from_ref(&path), false)?;
            ctx.workspace.observe_write(&path)?;
            Some(path)
        } else {
            None
        };
        let upload_files = if action == "upload" {
            Some(read_uploads(ctx, args)?)
        } else {
            None
        };
        self.config.validate_allowed_hosts()?;
        if slot.as_mut().is_some_and(|s| !s.process.alive()) {
            slot.take();
        }
        if slot.is_none() {
            let mut session = start(
                ctx,
                &self.config,
                remaining_timeout(end)?,
                self.pid.clone(),
                &self.interrupt,
                requested_tls.unwrap_or(false),
                progress,
            )?;
            self.session.watch(&mut session, IDLE)?;
            *slot = Some(session);
        }
        let remaining = remaining_timeout(end)?;
        if !timeout.is_zero() && remaining.is_zero() {
            slot.take();
            return Err("browser startup exceeded deadline".into());
        }
        if self.interrupt.load(Ordering::Acquire) {
            slot.take();
            return Err("browser operation cancelled during startup".into());
        }
        let mut request = args.clone();
        if let Some(Value::Object(fields)) = driver_request {
            request
                .as_object_mut()
                .ok_or("browser request must be an object")?
                .extend(fields);
        }
        // Let Playwright return its actionability diagnostic before the transport watchdog.
        // A stuck renderer still hits the outer deadline and retires the session.
        let millis = remaining.as_millis() as u64;
        request["timeout_ms"] = json!(if millis == 0 {
            0
        } else {
            millis.saturating_sub((millis / 5).min(2000)).max(1)
        });
        if let Some(files) = upload_files {
            request["upload_files"] = files;
        }
        let session = slot.as_mut().unwrap();
        // Tool::needs_approval gates this top-level request. Page callbacks/redirects cannot
        // authorize themselves: they only use the session's already-approved exact hosts.
        permit_requested_localhost(&mut session.allowed_hosts, &self.config, args)?;
        request["websocket_endpoints"] = json!(ws::websocket_endpoints(&session.allowed_hosts));
        let result = network::exchange(
            &mut session.process,
            request,
            remaining,
            &session.allowed_hosts,
            &self.interrupt,
        );
        session.last_used = Instant::now();
        let mut result = match result {
            Ok(result) => result,
            Err(error) => {
                slot.take();
                return Err(format!(
                    "Browser transport failed: {error}. Action effects may already have occurred; inspect the page before retrying."
                ));
            }
        };
        // An ordinary Playwright/action error preserves the tab and its evidence. Only
        // transport failure, cancellation or deadline failure discards the process.
        if let Some(error) = result["browser_error"].as_str() {
            return Err(error.to_owned());
        }
        state::finish(action, args, &ctx.config.state_dir, &mut result)?;
        if matches!(action, "run" | "call") {
            result = run::shape_output(&result, run::RUN_OUTPUT_MAX_BYTES);
        }
        match action {
            "requests" => result = requests::shape_requests(&result),
            "request" => result = requests::shape_request(&result),
            "webmcp_list" => result = webmcp::shape_list(&result),
            "webmcp_invoke" => result = webmcp::shape_invoke(&result)?,
            "webmcp_events" => result = webmcp::shape_events(&result),
            "har_stop" => {
                result = requests::write_har(&result, &session._state.path().join("artifacts"))?;
            }
            "record_stop" => {
                capture::finish_recording(&mut result, ctx.workspace.root(), &self.interrupt)?
            }
            "locate" => capture::finish_locate(
                &mut result,
                ctx.config,
                args["description"].as_str().unwrap_or_default(),
                Arc::clone(&self.interrupt),
            )?,
            _ => {}
        }
        if let Some(path) = download_path {
            let encoded = result
                .as_object_mut()
                .and_then(|object| object.remove("download_body"))
                .ok_or("browser download returned no body")?;
            let bytes = STANDARD
                .decode(encoded.as_str().ok_or("invalid browser download body")?)
                .map_err(|e| format!("invalid browser download encoding: {e}"))?;
            if bytes.len() > MAX_BODY {
                return Err("browser download exceeds 4 MiB".into());
            }
            // Re-check after the interaction before installing a staged file.
            if ctx.workspace.resolve(args["path"].as_str().unwrap())? != path {
                return Err(
                    "download destination changed during interaction; nothing written".into(),
                );
            }
            let mut staged = tempfile::NamedTempFile::new_in(path.parent().unwrap())
                .map_err(|e| format!("staging browser download: {e}"))?;
            staged
                .write_all(&bytes)
                .and_then(|()| crate::platform::fs::sync_file(staged.as_file()))
                .map_err(|e| format!("staging browser download: {e}"))?;
            staged
                .persist(&path)
                .map_err(|e| format!("installing browser download: {e}"))?;
            ctx.workspace.store().forget(&path);
            result["path"] = json!(ctx.workspace.rel(&path));
            result["bytes"] = json!(bytes.len());
        }
        Ok(result)
    }
}

fn read_uploads(ctx: &ToolContext, args: &Value) -> Result<Value, String> {
    let files = args["files"].as_array().ok_or("upload requires files")?;
    if files.is_empty() || files.len() > 8 {
        return Err("upload requires 1 to 8 workspace files".into());
    }
    let mut total = 0usize;
    let mut payloads = Vec::with_capacity(files.len());
    for input in files {
        let input = input.as_str().ok_or("upload file paths must be strings")?;
        let path = ctx.workspace.resolve(input)?;
        let file = std::fs::File::open(&path).map_err(|e| format!("upload {input:?}: {e}"))?;
        if !file.metadata().map_err(|e| e.to_string())?.is_file() {
            return Err(format!("upload {input:?} is not a regular file"));
        }
        let budget = (1024 * 1024usize).saturating_sub(total);
        let mut bytes = Vec::new();
        file.take(budget as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() > budget {
            return Err("upload files exceed the total 1 MiB limit".into());
        }
        total += bytes.len();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("upload filename is not UTF-8")?;
        payloads.push(json!({"name":name,"mimeType":"application/octet-stream","data":STANDARD.encode(bytes)}));
    }
    Ok(json!(payloads))
}

/// Only explicit, approved navigation can grant loopback access. Never called for page callbacks.
fn permit_requested_localhost(
    hosts: &mut Vec<String>,
    config: &BrowserConfig,
    args: &Value,
) -> Result<(), String> {
    if !config.auto_localhost || !matches!(args["action"].as_str(), Some("open" | "navigate")) {
        return Ok(());
    }
    let url = args["url"].as_str().ok_or("open/navigate requires URL")?;
    if url == "about:blank" {
        return Ok(());
    }
    let uri = parse_url(url)?;
    let host = uri.host().unwrap_or("");
    if !matches!(host, "localhost" | "127.0.0.1") {
        return Ok(());
    }
    // Uri::port() returns None for an out-of-range explicit port; do not mistake it for port 80.
    let suffix = uri
        .authority()
        .unwrap()
        .as_str()
        .strip_prefix(host)
        .unwrap_or("");
    let port = if suffix.is_empty() {
        if uri.scheme_str() == Some("https") {
            443
        } else {
            80
        }
    } else {
        let text = suffix
            .strip_prefix(':')
            .ok_or("invalid localhost authority")?;
        if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
            return Err("invalid localhost port".into());
        }
        text.parse::<u16>()
            .ok()
            .filter(|p| *p != 0)
            .ok_or("invalid localhost port")?
    };
    let authority = format!("{host}:{port}");
    if !hosts.contains(&authority) {
        // Bound configured hosts plus session grants; no unbounded navigation history.
        if hosts.len() >= 256 {
            return Err("browser session host limit reached; shut down the browser before opening more local endpoints".into());
        }
        hosts.push(authority);
    }
    Ok(())
}

// Seatbelt profile helpers: only the macOS driver sandbox (and its tests) builds profiles.
#[cfg(any(target_os = "macos", test))]
fn profile_path(path: &Path) -> Result<String, String> {
    let path = path.to_str().ok_or("dependency path is not UTF-8")?;
    if !Path::new(path).is_absolute()
        || path
            .chars()
            .any(|c| c == '"' || c == '\\' || c.is_control())
    {
        return Err("invalid browser dependency path for sandbox".into());
    }
    Ok(format!("\"{path}\""))
}
fn operator_dependency(workspace: &Path, entry: &Path) -> Result<PathBuf, String> {
    let entry = entry
        .canonicalize()
        .map_err(|e| format!("Playwright module: {e}"))?;
    if entry.starts_with(workspace) {
        return Err("browser refuses workspace-owned Playwright code before requiring it; install Playwright outside the editable workspace and configure browser.playwright_module to that external absolute path".into());
    }
    Ok(entry)
}
#[cfg(any(target_os = "macos", test))]
fn dependency_metadata(paths: &[&Path]) -> Result<String, String> {
    let ancestors = paths
        .iter()
        .flat_map(|path| path.ancestors().skip(1))
        .collect::<std::collections::BTreeSet<_>>();
    let mut rules = String::from("(allow file-read-metadata");
    for ancestor in ancestors {
        rules.push_str(&format!(" (literal {})", profile_path(ancestor)?));
    }
    rules.push_str(")\n");
    Ok(rules)
}
#[cfg(any(target_os = "macos", test))]
fn state_unix_ipc(state: &Path) -> Result<String, String> {
    profile_path(state)?;
    let prefix = regex::escape(state.to_str().ok_or("browser state path is not UTF-8")?);
    Ok(format!(
        "(allow network-bind network-inbound (local unix-socket (path-regex #\"^{prefix}/\")))\n(allow network-outbound (remote unix-socket (path-regex #\"^{prefix}/\")))\n"
    ))
}
fn chromium_bundle_root(executable: &Path) -> Result<&Path, String> {
    executable
        .ancestors()
        .find(|ancestor| {
            ancestor
                .extension()
                .is_some_and(|extension| extension == "app")
        })
        .or_else(|| executable.parent())
        .ok_or_else(|| "Chromium executable has no parent".into())
}

const RELAY_REQUIRES_ATTACH: &str = "browser relay requires browser.allow_attach = true. Enable \"Allow attach\" in Settings → Browser (or set browser.allow_attach = true), then retry.";

/// `DIAL_BROWSER_RELAY` overrides `browser.relay` when it holds a recognised value.
fn relay_enabled(config: &BrowserConfig) -> bool {
    cmux::parse_flag(
        std::env::var("DIAL_BROWSER_RELAY").ok().as_deref(),
        config.relay,
    )
}

#[cfg(any(target_os = "linux", test))]
fn linux_launch_mode(headless: bool, attached: bool) -> Result<(), String> {
    if !headless && !attached {
        return Err("Linux browser containment does not expose your desktop display. Set browser.headless = true to launch isolated Chromium, or explicitly attach to a visible operator browser using the loopback CDP or browser relay settings.".into());
    }
    Ok(())
}

const IDLE: Duration = Duration::from_secs(600);
const SAVE_TIMEOUT: Duration = Duration::from_secs(10);

fn start(
    ctx: &ToolContext,
    config: &BrowserConfig,
    timeout: Duration,
    pid: Arc<AtomicI32>,
    interrupt: &AtomicBool,
    ignore_https_errors: bool,
    progress: InstallProgress<'_>,
) -> Result<BrowserSession, String> {
    #[cfg(target_os = "macos")]
    Sandbox::detect()
        .available()
        .map_err(|e| format!("browser requires an OS sandbox: {e}"))?;
    #[cfg(windows)]
    if ctx.config.sandbox.mode == SandboxMode::Strict {
        return Err("browser on Windows supports sandbox.mode = \"dev\" (Low integrity) or \"off\"; strict isolation is unavailable".into());
    }
    let end = execution_deadline(timeout);
    let cdp = match config.cdp_url.as_deref() {
        Some(raw) => {
            if !config.allow_attach {
                return Err("browser.cdp_url requires browser.allow_attach = true".into());
            }
            Some(attach::validate_cdp_url(raw)?)
        }
        None if relay_enabled(config) => {
            if !config.allow_attach {
                return Err(RELAY_REQUIRES_ATTACH.into());
            }
            let cancelled = || interrupt.load(Ordering::Acquire);
            let url = crate::browser_relay::client::resolve(
                &config.relay_url,
                &ctx.config.user_dir,
                &cancelled,
            )
            .map_err(|error| format!("browser relay: {error}"))?;
            Some(attach::validate_cdp_url(&url)?)
        }
        None => None,
    };
    #[cfg(target_os = "linux")]
    linux_launch_mode(config.headless, cdp.is_some())?;
    let profile_file = match config.profile.as_deref() {
        Some(name) => {
            profile::validate_profile_name(name)?;
            Some(profile::profile_path(&ctx.config.state_dir, name)?)
        }
        None => None,
    };
    let storage_state = match &profile_file {
        Some(path) => profile::load(path)?,
        None => None,
    };
    let env = deps::Env::current(&ctx.config.user_dir).outside_workspace(ctx.workspace.root());
    let trusted = browser_node(
        config,
        ctx.workspace.root(),
        &env,
        Some(interrupt),
        &mut progress.lines("Node.js"),
    )?;
    let runtime = runtime::provision(interrupt, installation_allowed(config), || {
        let bun = provision_bun(ctx, &env, interrupt, progress)?;
        progress.phase("Installing pinned browser dependencies…");
        Ok(bun)
    })?;
    if interrupt.load(Ordering::Acquire) {
        return Err("browser startup cancelled".into());
    }
    let builtin = config.playwright_module.trim().is_empty();
    let browsers = builtin.then_some(runtime.browsers.as_path());
    progress.phase("Checking browser runtime…");
    let (entry, mut meta) = probe(ctx, &trusted, config, &runtime, &pid, interrupt, end)?;
    let node = PathBuf::from(meta["node"].as_str().ok_or("Node executable missing")?)
        .canonicalize()
        .map_err(|e| format!("Node executable: {e}"))?;
    let expected = chromium_path(config, &meta)?;
    let discover = |expected: &Path| {
        discover::installed_chromium(
            config,
            ctx.workspace.root(),
            Some(expected),
            &runtime.browsers,
        )
    };
    let executable = if cdp.is_some() {
        // Attaching never launches Chromium or requires a local installation.
        expected
    } else if let Some(found) = discover(&expected) {
        found
    } else if config.chromium_executable.is_some() {
        return Err(format!(
            "browser.chromium_executable {expected:?} is not usable; point it at an installed Chrome/Chromium outside the workspace or remove it"
        ));
    } else if builtin && installation_allowed(config) {
        progress.phase("Downloading Chromium…");
        runtime::install_chromium(&node, &runtime, interrupt)?;
        progress.phase("Checking Chromium installation…");
        (_, meta) = probe(ctx, &trusted, config, &runtime, &pid, interrupt, end)?;
        discover(&chromium_path(config, &meta)?)
            .ok_or("Chromium installation did not produce a usable executable")?
    } else {
        let executable_path = expected;
        let cli = entry.with_file_name("cli.js");
        return Err(format!(
            "Chromium is not installed ({executable_path:?}) and no other Chromium, Chrome or Edge was found. Fix: run `{} {} install chromium`, or set browser.chromium_executable to an installed Chrome/Chromium{}",
            node.display(),
            cli.display(),
            if builtin {
                ""
            } else {
                ", or remove browser.playwright_module to use the built-in runtime"
            }
        ));
    };
    if interrupt.load(Ordering::Acquire) {
        return Err("browser startup cancelled".into());
    }
    // Stealth applies to launched headless Chromium only, never to an attached user browser.
    let stealth_request =
        if stealth::enabled_from_config(config.stealth) && config.headless && cdp.is_none() {
            let executable_text = executable
                .to_str()
                .ok_or("Chromium executable path is not valid UTF-8")?;
            json!({
                "script": stealth::injection_script(),
                "args": stealth::launch_args(),
                "ignoreDefaultArgs": stealth::ignored_default_args(Some(executable_text)),
            })
        } else {
            Value::Null
        };
    let readability = runtime
        .readability
        .canonicalize()
        .map_err(|e| format!("browser runtime readability: {e}"))?;
    let runtime_root = runtime
        .root
        .canonicalize()
        .map_err(|e| format!("browser runtime: {e}"))?;
    let package_root = entry
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "node_modules"))
        .or_else(|| entry.parent())
        .ok_or("Playwright entry has no parent")?
        .to_path_buf();
    let reads = vec![
        package_root,
        runtime_root,
        chromium_bundle_root(&executable)?.to_path_buf(),
        node.parent()
            .ok_or("Node executable has no parent")?
            .to_path_buf(),
    ];
    let orphan_dir = ctx.config.state_dir.join("browser").join("orphans");
    orphans::sweep(&orphan_dir, |driver| {
        let _ = driver.signal_group(SIGKILL);
    });
    let state = tempfile::Builder::new()
        .prefix("dial-browser-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let state_path = state.path().canonicalize().map_err(|e| e.to_string())?;
    let artifacts = state_path.join("artifacts");
    std::fs::create_dir(&artifacts)
        .map_err(|e| format!("creating browser artifacts directory: {e}"))?;
    let state_os = state_path.clone().into_os_string();
    let mut env: Vec<(&str, OsString)> = vec![
        ("PATH", std::env::var_os("PATH").unwrap_or_default()),
        ("HOME", state_os.clone()),
        ("TMPDIR", state_os.clone()),
        ("TEMP", state_os.clone()),
        ("TMP", state_os.clone()),
        ("MAC_CHROMIUM_TMPDIR", state_os),
        ("LANG", "en_US.UTF-8".into()),
        ("DIAL_PLAYWRIGHT", entry.into_os_string()),
        ("DIAL_CHROMIUM", executable.into_os_string()),
        ("DIAL_READABILITY", readability.into_os_string()),
        ("DIAL_BROWSER_ARTIFACTS", artifacts.into_os_string()),
    ];
    if let Some(browsers) = browsers {
        env.push(("PLAYWRIGHT_BROWSERS_PATH", browsers.as_os_str().to_owned()));
    }
    if let Some(cdp) = &cdp {
        env.push(("DIAL_CDP_URL", OsString::from(cdp)));
    }
    // Keep this executable separate from the low-integrity writable browser state. The
    // ordinary verified cache is used for preflight, but is deliberately hidden at launch.
    #[cfg(windows)]
    let node_dir = if !ctx.workspace.unsandboxed
        && config.node == "node"
        && crate::setup::deps::bundled_node::available()
    {
        let parent = crate::tools::exec::kernel::bundled_runtime_parent(ctx.workspace)?;
        Some(
            tempfile::Builder::new()
                .prefix("dial-browser-node-")
                .tempdir_in(parent)
                .map_err(|e| format!("creating browser Node.js directory: {e}"))?,
        )
    } else {
        None
    };
    #[cfg(windows)]
    let node = match &node_dir {
        Some(dir) => crate::setup::deps::bundled_node::stage_browser_driver(dir)?,
        None => node,
    };
    let mut command = driver_command(ctx, &node, &reads, &state_path, cdp.is_some())?;
    command
        .env_clear()
        .envs(crate::tools::exec::sandbox::windows_system_env())
        .envs(env)
        .current_dir(ctx.workspace.root());
    let process = JsonProcess::start(command, pid.clone())
        .map_err(|e| format!("starting browser driver with Node {node:?}: {e}"))?;
    let driver_pid = pid.load(Ordering::Acquire);
    let owner =
        ProcId::current().ok_or("cannot record browser process ownership for orphan cleanup")?;
    let driver = ProcId::of(driver_pid).ok_or_else(|| {
        format!("browser driver using Node {node:?} exited before it could be recorded")
    })?;
    orphans::write(&orphan_dir, owner, driver)?;
    let mut session = BrowserSession {
        process,
        _state: state,
        #[cfg(windows)]
        _node_dir: node_dir,
        allowed_hosts: config.allowed_hosts.clone(),
        last_used: Instant::now(),
        idle_cancel: None,
        profile: profile_file,
        orphan_dir,
        driver_pid,
        ignore_https_errors,
    };
    if interrupt.load(Ordering::Acquire) {
        return Err("browser startup cancelled".into());
    }
    let remaining = remaining_timeout(end)?;
    if !timeout.is_zero() && remaining.is_zero() {
        return Err("browser startup exceeded deadline".into());
    }
    let initialized = session
        .process
        .request(
            json!({
                "action":"initialize",
                "timeout_ms":remaining.as_millis() as u64,
                "headless":config.headless,
                "record_video":config.record_video,
                "ignore_https_errors":ignore_https_errors,
                "storage_state":storage_state,
                "websocket_endpoints":ws::websocket_endpoints(&config.allowed_hosts),
                "stealth":stealth_request
            }),
            remaining,
            |_| Err("unexpected startup network".into()),
        )
        .map_err(|e| format!("initializing browser driver with Node {node:?}: {e}"))?;
    if let Some(error) = initialized["browser_error"].as_str() {
        return Err(error.to_owned());
    }
    Ok(session)
}

/// Start-time dependency probe. Resolve without evaluating, validate the entry's trust boundary,
/// then require it to discover Chromium (honoring PLAYWRIGHT_BROWSERS_PATH when set).
fn probe(
    ctx: &ToolContext,
    trusted: &Path,
    config: &BrowserConfig,
    runtime: &runtime::Runtime,
    pid: &Arc<AtomicI32>,
    interrupt: &AtomicBool,
    end: Option<Instant>,
) -> Result<(PathBuf, Value), String> {
    let builtin = config.playwright_module.trim().is_empty();
    let module = if builtin {
        runtime.entry.as_os_str()
    } else {
        std::ffi::OsStr::new(&config.playwright_module)
    };
    let mut command = Command::new(trusted);
    command
        .args(["-e", PREFLIGHT])
        .env_clear()
        .envs(crate::tools::exec::sandbox::windows_system_env())
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("DIAL_PLAYWRIGHT", module)
        .current_dir(ctx.workspace.root());
    if builtin {
        command.env("PLAYWRIGHT_BROWSERS_PATH", &runtime.browsers);
    }
    let mut process = JsonProcess::start(command, pid.clone()).map_err(|e| {
        format!(
            "cannot start browser.node {:?}; install Node.js: {e}",
            trusted
        )
    })?;
    if interrupt.load(Ordering::Acquire) {
        return Err("browser dependency discovery cancelled".into());
    }
    let info = process.request(json!({}), remaining_timeout(end)?, |_| {
        Err("unexpected dependency callback".into())
    })?;
    let entry = PathBuf::from(info["entry"].as_str().ok_or("Playwright entry missing")?);
    let entry = if builtin {
        entry
            .canonicalize()
            .map_err(|e| format!("browser runtime entry: {e}"))?
    } else {
        operator_dependency(ctx.workspace.root(), &entry)?
    };
    let meta = process.request(json!({"entry": entry}), remaining_timeout(end)?, |_| {
        Err("unexpected dependency callback".into())
    })?;
    Ok((entry, meta))
}

fn chromium_path(config: &BrowserConfig, meta: &Value) -> Result<PathBuf, String> {
    config
        .chromium_executable
        .as_deref()
        .or(meta["executable"].as_str())
        .map(PathBuf::from)
        .ok_or_else(|| "Chromium executable missing".to_owned())
}

impl BrowserSession {
    /// Save the storage-state profile when one is configured. Errors are returned, never ignored by shutdown.
    fn save_profile(&mut self) -> Result<(), String> {
        let Some(path) = self.profile.clone() else {
            return Ok(());
        };
        let state =
            self.process
                .request(json!({"action":"storage_state"}), SAVE_TIMEOUT, |_| {
                    Err("unexpected storage callback".into())
                })?;
        if let Some(error) = state["browser_error"].as_str() {
            return Err(error.to_owned());
        }
        profile::save(&path, &state["storage_state"])
    }
}

impl Drop for BrowserSession {
    fn drop(&mut self) {
        orphans::forget(&self.orphan_dir, std::process::id() as i32, self.driver_pid);
    }
}

/// Close the session: save its profile first, then drop the process group.
fn retire(slot: &mut Option<BrowserSession>) -> Result<(), String> {
    let Some(mut session) = slot.take() else {
        return Ok(());
    };
    session.save_profile()
}

#[cfg(target_os = "macos")]
fn driver_command(
    ctx: &ToolContext,
    node: &Path,
    reads: &[PathBuf],
    state: &Path,
    network: bool,
) -> Result<Command, String> {
    let mut policy = sandbox_profile(
        ctx.workspace.root(),
        ctx.workspace.additional_roots(),
        network,
    )?;
    let mut subpaths = String::new();
    for path in reads {
        subpaths.push_str(&format!(" (subpath {})", profile_path(path)?));
    }
    policy.push_str(&format!(
        "(allow file-read*{subpaths})\n(allow file-read* file-write* (subpath {}))\n",
        profile_path(state)?
    ));
    let mut metadata: Vec<&Path> = reads.iter().map(PathBuf::as_path).collect();
    metadata.push(node);
    metadata.push(state);
    policy.push_str(&dependency_metadata(&metadata)?);
    policy.push_str(&state_unix_ipc(state)?);
    policy.push_str("(allow iokit-open (iokit-user-client-class \"RootDomainUserClient\") (iokit-user-client-class \"IOSurfaceRootUserClient\") (iokit-user-client-class \"IOSurfaceSendRight\"))\n");
    policy.push_str("(allow mach-register (global-name-regex #\"(^|\\.)MachPortRendezvousServer\\.[0-9]+$\"))\n");
    policy.push_str("(allow mach-register (global-name-regex #\"(^|\\.)apps\\.[A-F0-9]+$\"))\n");
    let mut command = Command::new("/usr/bin/sandbox-exec");
    command
        .args(["-p", &policy])
        .arg(node)
        .args(["-e"])
        .arg(driver_source());
    Ok(command)
}

#[cfg(target_os = "linux")]
fn driver_command(
    _ctx: &ToolContext,
    node: &Path,
    reads: &[PathBuf],
    state: &Path,
    network: bool,
) -> Result<Command, String> {
    let writable = [state.to_path_buf()];
    let mut read_only = bwrap::system_read_roots();
    for path in reads {
        if !read_only.contains(path) {
            read_only.push(path.clone());
        }
    }
    let plan = bwrap::Plan {
        read_only: &read_only,
        writable: &writable,
        network,
        cwd: state,
    };
    bwrap::command(
        &plan,
        node,
        &[OsString::from("-e"), OsString::from(driver_source())],
    )
}

/// Windows runs the driver from a file in the private state directory: the bundled source is
/// larger than the 32,767-character command line. Under `dev`, Node and Chromium run at Low
/// integrity with only the workspace policy's roots and the state directory writable.
#[cfg(windows)]
fn driver_command(
    ctx: &ToolContext,
    node: &Path,
    _reads: &[PathBuf],
    state: &Path,
    _network: bool,
) -> Result<Command, String> {
    use crate::tools::exec::sandbox::{Policy, Sandbox};
    let script = state.join("driver.cjs");
    std::fs::write(&script, driver_source()).map_err(|e| format!("writing browser driver: {e}"))?;
    let workspace = ctx.workspace;
    if workspace.unsandboxed {
        let mut command = Command::new(node);
        command.arg(&script);
        return Ok(command);
    }
    crate::tools::exec::shell::windows_enforceable(workspace)?;
    let Policy::Dev {
        deny_read,
        mut extra_write,
        allow_network,
        serial_ports,
    } = workspace.sandbox_policy()
    else {
        return Err("browser on Windows supports sandbox.mode = \"dev\" or \"off\"".into());
    };
    extra_write.push(state.to_path_buf());
    let policy = Policy::Dev {
        deny_read,
        extra_write,
        allow_network,
        serial_ports,
    };
    let node = node.to_str().ok_or("Node executable path is not UTF-8")?;
    let script = script.to_str().ok_or("browser state path is not UTF-8")?;
    workspace
        .sandbox
        .clone()
        .unwrap_or_else(Sandbox::detect)
        .command_with_policy(workspace.root(), &policy, node, &[script])
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn driver_command(
    _ctx: &ToolContext,
    _node: &Path,
    _reads: &[PathBuf],
    _state: &Path,
    _network: bool,
) -> Result<Command, String> {
    Err("browser requires macOS, Linux, or Windows with sandbox.mode = off".into())
}

#[derive(Debug)]
struct BrowserResolver {
    allowed_hosts: Vec<String>,
    interrupt: Arc<AtomicBool>,
}
impl BrowserResolver {
    fn check(&self, uri: &ureq::http::Uri, ip: std::net::IpAddr) -> Option<&'static str> {
        let reason = blocked_reason(ip)?;
        let host = uri.host().unwrap_or("");
        let port = uri
            .port_u16()
            .unwrap_or(if uri.scheme_str() == Some("https") {
                443
            } else {
                80
            });
        let permitted = self.allowed_hosts.iter().any(|entry| {
            entry
                .rsplit_once(':')
                .is_some_and(|(allowed_host, allowed_port)| {
                    allowed_host == host && allowed_port.parse::<u16>().ok() == Some(port)
                })
        });
        if permitted && matches!(reason, "private" | "unique local (private)") {
            return None;
        }
        if permitted
            && reason == "loopback"
            && matches!(host, "localhost" | "127.0.0.1")
            && ip.is_loopback()
        {
            return None;
        }
        Some(reason)
    }
}
impl Resolver for BrowserResolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        if self.interrupt.load(Ordering::Acquire) {
            return Err(ureq::Error::Other(Box::new(crate::llm::Interrupted)));
        }
        let addresses = DefaultResolver::default().resolve(uri, config, timeout)?;
        if self.interrupt.load(Ordering::Acquire) {
            return Err(ureq::Error::Other(Box::new(crate::llm::Interrupted)));
        }
        for address in addresses.iter() {
            if let Some(reason) = self.check(uri, address.ip()) {
                return Err(ureq::Error::Io(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!(
                        "refusing browser request to {}: {reason} address ({})",
                        uri.host().unwrap_or("?"),
                        address.ip()
                    ),
                )));
            }
        }
        Ok(addresses)
    }
}

fn bridge(
    event: &Value,
    timeout: Duration,
    allowed_hosts: &[String],
    interrupt: Arc<AtomicBool>,
) -> Result<Value, String> {
    if interrupt.load(Ordering::Acquire) {
        return Err("browser request cancelled".into());
    }
    let timeout = match event.get("expires_at_ms").and_then(Value::as_u64) {
        Some(expiry) => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_millis();
            let remaining = u128::from(expiry).saturating_sub(now);
            if remaining == 0 {
                return Err("browser request expired".into());
            }
            if timeout.is_zero() {
                Duration::from_millis(remaining.min(u128::from(u64::MAX)) as u64)
            } else {
                timeout.min(Duration::from_millis(
                    remaining.min(u128::from(u64::MAX)) as u64
                ))
            }
        }
        None => timeout,
    };
    if event.get("callback").and_then(Value::as_str) != Some("http") {
        return Err("unsupported browser callback".into());
    }
    let uri = parse_url(event["url"].as_str().ok_or("request URL missing")?)?;
    let method = event["method"].as_str().ok_or("HTTP method missing")?;
    let data = STANDARD
        .decode(event.get("body").and_then(Value::as_str).unwrap_or(""))
        .map_err(|e| e.to_string())?;
    if data.len() > 1024 * 1024 {
        return Err("browser request body exceeds 1 MiB".into());
    }
    // Resolve/connect/write have short explicit phase bounds; header/body/TLS waits poll cancellation below TLS.
    let phase = if timeout.is_zero() {
        Duration::from_millis(500)
    } else {
        timeout.min(Duration::from_millis(500))
    };
    // User routes apply only after the allowed-host guard permits the URL; a refused URL fails here.
    if let Some(rules) = event
        .get("routes")
        .and_then(Value::as_array)
        .filter(|rules| !rules.is_empty())
    {
        let rules = routes::rules_from_json(&json!(rules))?;
        let resource_type = event
            .get("resource_type")
            .and_then(Value::as_str)
            .unwrap_or("");
        let guard = BrowserResolver {
            allowed_hosts: allowed_hosts.to_vec(),
            interrupt: interrupt.clone(),
        };
        let decision = routes::decide(
            event["url"].as_str().unwrap_or(""),
            resource_type,
            &rules,
            || {
                guard
                    .resolve(
                        &uri,
                        &ureq::config::Config::default(),
                        NextTimeout {
                            after: ureq::unversioned::transport::time::Duration::from(phase),
                            reason: ureq::Timeout::Resolve,
                            ..NextTimeout::default()
                        },
                    )
                    .map(|_| ())
                    .map_err(|error| format!("browser guarded HTTP request: {error}"))
            },
        );
        match decision {
            routes::Decision::Blocked(reason) => return Err(reason),
            routes::Decision::Matched {
                kind: routes::Kind::Continue,
                ..
            }
            | routes::Decision::Continue => {}
            routes::Decision::Matched { id, kind } => {
                return Ok(json!({"route": {"id": id, "kind": kind.as_str()}}));
            }
        }
    }
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None)
        .timeout_global((!timeout.is_zero()).then_some(timeout))
        .timeout_resolve(Some(phase))
        .timeout_connect(Some(phase))
        .timeout_send_request(Some(phase))
        .build();
    let agent = crate::llm::cancellable_agent_with_resolver(
        config,
        interrupt.clone(),
        BrowserResolver {
            allowed_hosts: allowed_hosts.to_vec(),
            interrupt,
        },
    );
    let mut request = ureq::http::Request::builder().method(method).uri(uri);
    if let Some(headers) = event["headers"].as_object() {
        for (name, value) in headers {
            if matches!(
                name.to_ascii_lowercase().as_str(),
                "host"
                    | "connection"
                    | "content-length"
                    | "accept-encoding"
                    | "proxy-authorization"
                    | "proxy-connection"
            ) {
                continue;
            }
            if let Some(value) = value.as_str() {
                request = request.header(name, value);
            }
        }
    }
    let request = request
        .body(data.as_slice())
        .map_err(|e| format!("browser HTTP request: {e}"))?;
    let mut response = agent
        .run(request)
        .map_err(|e| format!("browser guarded HTTP request: {e}"))?;
    let status = response.status().as_u16();
    let mut headers = serde_json::Map::new();
    for (name, value) in response.headers() {
        if matches!(
            name.as_str(),
            "content-length" | "content-encoding" | "transfer-encoding" | "connection"
        ) {
            continue;
        }
        if let Ok(value) = value.to_str() {
            let key = name.as_str();
            if let Some(existing) = headers.get_mut(key) {
                if let serde_json::Value::Array(values) = existing {
                    values.push(json!(value));
                } else {
                    let first = std::mem::replace(existing, serde_json::Value::Null);
                    *existing = json!([first, value]);
                }
            } else {
                headers.insert(key.into(), json!(value));
            }
        }
    }
    let limit = if event["resource_type"] == "script" {
        MAX_SCRIPT_BODY
    } else {
        MAX_BODY
    };
    let mut body = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(limit as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|e| format!("browser response body: {e}"))?;
    if body.len() > limit {
        return Err(format!(
            "browser response exceeds {} MiB",
            limit / (1024 * 1024)
        ));
    }
    Ok(json!({"status":status,"headers":headers,"body":STANDARD.encode(body)}))
}

#[cfg(test)]
mod tests;
