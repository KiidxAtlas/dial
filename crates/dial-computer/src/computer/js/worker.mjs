// Computer desktop worker. Runs desktop scripts and bridges native desktop
// operations to the host over line-delimited JSON on stdio. Self-contained:
// spawned as `node --input-type=module -e <source>` or as a file.

import { AsyncLocalStorage } from "node:async_hooks";
import { createHash, randomUUID } from "node:crypto";
import { Console } from "node:console";
import * as fsp from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import readline from "node:readline";
import { format } from "node:util";
import { Writable } from "node:stream";
import { setTimeout as delay } from "node:timers/promises";
import * as vm from "node:vm";
import * as nodeModule from "node:module";
import { createRequire, isBuiltin } from "node:module";
import { existsSync, mkdtempSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { fileURLToPath, pathToFileURL } from "node:url";

const AsyncFunction = Object.getPrototypeOf(async function () {}).constructor;

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/** Tool-facing failure whose message is shown to the model verbatim. */
class ToolError extends Error {
	constructor(message, options) {
		super(message, options);
		this.name = "ToolError";
	}
}

/** Raised when a tool operation is aborted (signal, timeout, revocation, close). */
class ToolAbortError extends Error {
	constructor(message = "Operation aborted", options) {
		super(message, options);
		this.name = "ToolAbortError";
	}
}

function abortError(signal) {
	return signal.reason instanceof ToolAbortError ? signal.reason : new ToolAbortError(undefined, { cause: signal.reason });
}

function throwIfAborted(signal) {
	if (signal?.aborted) throw abortError(signal);
}

function errorPayload(error) {
	if (error instanceof ToolAbortError) {
		return { name: error.name, message: error.message, stack: error.stack, isToolError: false, isAbort: true };
	}
	if (error instanceof ToolError) {
		return { name: error.name, message: error.message, stack: error.stack, isToolError: true, isAbort: false };
	}
	if (error instanceof Error) {
		return { name: error.name, message: error.message, stack: error.stack, isToolError: false, isAbort: false };
	}
	return { name: "Error", message: String(error), isToolError: false, isAbort: false };
}

function replyError(payload) {
	if (!payload || typeof payload !== "object") return new Error(String(payload));
	if (payload.isAbort) {
		const error = new ToolAbortError(payload.message || "Tool call aborted");
		if (payload.stack) error.stack = payload.stack;
		return error;
	}
	const ErrorType = payload.isToolError ? ToolError : Error;
	const error = new ErrorType(payload.message);
	if (payload.name) error.name = payload.name;
	if (payload.stack) error.stack = payload.stack;
	return error;
}

function nativeError(error) {
	return new ToolError(error instanceof Error ? error.message : String(error));
}

// ---------------------------------------------------------------------------
// Protocol transport (stdout is reserved for protocol lines)
// ---------------------------------------------------------------------------

const protocolOut = process.stdout.write.bind(process.stdout);
// Stray writes from user code must not corrupt the protocol stream.
process.stdout.write = (chunk, ...rest) => process.stderr.write(chunk, ...rest);

function writeLine(message) {
	protocolOut(`${JSON.stringify(message)}\n`);
}

// Native ids carry a per-process nonce so a reply can never settle a request from another worker.
const nativeInstance = randomUUID();
let nativeSeq = 0;
const pendingNative = new Map();

/** Requests one native desktop operation from the host and awaits its result. */
function native(method, args = {}) {
	const id = `native-${nativeInstance}-${++nativeSeq}`;
	return new Promise((resolve, reject) => {
		pendingNative.set(id, { resolve, reject });
		writeLine({ type: "native", id, method, args });
	});
}


function settleNative(message) {
	const entry = pendingNative.get(message.id);
	if (!entry) return;
	pendingNative.delete(message.id);
	if (message.ok) entry.resolve(message.value);
	else entry.reject(replyError(message.error));
}

/** Native session facade: every method forwards to the host's DesktopSession. */
function createNativeSession() {
	// Share only simultaneous reads of the same handle. Any intervening native
	// operation (especially input), or yielding the JS turn, invalidates it.
	let lastRead;
	function readHandle(method, key, args) {
		if (typeof key !== "string") return native(method, args);
		if (lastRead?.seq === nativeSeq && lastRead.method === method && lastRead.key === key) {
			return lastRead.pending.then(value => structuredClone(value));
		}
		const pending = native(method, args);
		lastRead = { method, key, seq: nativeSeq, pending };
		queueMicrotask(() => { if (lastRead?.pending === pending) lastRead = undefined; });
		return pending;
	}
	return {
		capabilities: () => native("capabilities"),
		listDisplays: () => native("listDisplays"),
		listWindows: diagnostics => native("listWindows", { diagnostics }),
		getWindow: id => readHandle("getWindow", id, { id }),
		capture: (target, caps) => native("capture", { target, caps }),
		captureDiff: (target, caps) => native("captureDiff", { target, caps }),
		captureRegion: (target, region, caps) => native("captureRegion", { target, region, caps }),
		batch: (target, steps, options) => native("batch", { target, steps, options }),
		cancel: reason => native("cancel", { reason }),
		retire: () => native("retire"),
		listApplications: options => native("listApplications", { options }),
		openApplication: (id, options) => native("openApplication", { id, options }),
		menuItems: (target, path) => native("menuItems", { target, path }),
		menuSelect: (target, path, options) => native("menuSelect", { target, path, options }),
		observe: (target, caps, axOptions) => native("observe", { target, caps, axOptions }),
		holdKeys: (target, keys, options) => native("holdKeys", { target, keys, options }),
		holdMouse: (target, x, y, options) => native("holdMouse", { target, x, y, options }),
		acquireControl: () => native("acquireControl"),
		releaseControl: () => native("releaseControl"),
		controlState: () => native("controlState"),
		bringToCurrentSpace: windowId => native("bringToCurrentSpace", { windowId }),
		click: (target, x, y, opts) => native("click", { target, x, y, opts }),
		moveMouse: (target, x, y, opts) => native("moveMouse", { target, x, y, opts }),
		drag: (target, points, opts) => native("drag", { target, path: points, opts }),
		scroll: (target, x, y, dx, dy, opts) => native("scroll", { target, x, y, dx, dy, opts }),
		typeText: (target, text, opts) => native("typeText", { target, text, opts }),
		keyChord: (target, keys, opts) => native("keyChord", { target, keys, opts }),
		mouseDown: (target, x, y, opts) => native("mouseDown", { target, x, y, opts }),
		mouseUp: (target, x, y, opts) => native("mouseUp", { target, x, y, opts }),
		keyDown: (target, key, opts) => native("keyDown", { target, key, opts }),
		keyUp: (target, key, opts) => native("keyUp", { target, key, opts }),
		cursorPosition: () => native("cursorPosition"),
		raiseWindow: windowId => native("raiseWindow", { windowId }),
		setWindowBounds: (windowId, bounds) => native("setWindowBounds", { windowId, bounds }),
		windowAction: (windowId, action) => native("windowAction", { windowId, action }),
		ocr: (target, caps) => native("ocr", { target, caps }),
		quitApplication: (id, force) => native("quitApplication", { id, force }),
		openUrl: url => native("openUrl", { url }),
		openPath: path => native("openPath", { path }),
		axSnapshot: (target, opts) => native("axSnapshot", { target, opts }),
		axQuery: (target, query) => native("axQuery", { target, query }),
		axElementAt: (target, x, y) => native("axElementAt", { target, x, y }),
		axFocused: () => native("axFocused"),
		axNode: reference => readHandle("axNode", reference, { reference }),
		axAttributes: reference => native("axAttributes", { reference }),
		axChildren: reference => native("axChildren", { reference }),
		axParent: reference => native("axParent", { reference }),
		axPerform: (reference, action) => native("axPerform", { reference, action }),
		axSetValue: (reference, value) => native("axSetValue", { reference, value }),
		axFocus: reference => native("axFocus", { reference }),
		axClick: (reference, opts) => native("axClick", { reference, opts }),
		verifiedPress: req => native("verifiedPress", req),
		verifiedActivationClick: req => native("verifiedActivationClick", req),
		verifiedFill: req => native("verifiedFill", req),
		verifiedSaveExport: req => native("verifiedSaveExport", req),
		taskStart: (taskId, goal) => native("taskStart", { taskId, goal }),
		taskGet: taskId => native("taskGet", { taskId }),
		taskList: () => native("taskList"),
		taskRecordStep: (taskId, step) => native("taskRecordStep", { taskId, step }),
		taskBlock: req => native("taskBlock", req),
		taskResume: (taskId, answer) => native("taskResume", { taskId, answer }),
		taskComplete: (taskId, evidence) => native("taskComplete", { taskId, evidence }),
	};
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

const runContexts = new AsyncLocalStorage();

async function nativeCall(signal, call) {
	throwIfAborted(signal);
	try {
		const value = await call();
		throwIfAborted(signal);
		return value;
	} catch (error) {
		throwIfAborted(signal);
		if (error instanceof ToolAbortError) {
			// A script catching a native cancellation must not be able to issue
			// fresh input under the next native generation in this same run.
			const context = runContexts.getStore();
			if (context?.signal === signal) context.abort(error);
			throw error;
		}
		throw nativeError(error);
	}
}

// Accept locate() results without silently dropping a target or embedded options.
function pointerArgs(method, target, x, y, options) {
	if (x && typeof x === "object") {
		const label = method === "scroll" ? "scroll point (pass {dx, dy} separately)" : `${method} point (pass options separately)`;
		strictObject(x, ["x", "y", "target", "width", "height", "model"], label);
		if (x.target !== undefined && x.target !== target) throw new ToolError(`${method}: point belongs to another target`);
		const isPlainObject = value => value !== null && typeof value === "object" && !Array.isArray(value);
		// Allow `scroll({x, y}, {dx, dy}, {takeover: true})` by merging the third options object.
		if (method === "scroll" && isPlainObject(y) && isPlainObject(options)) {
			options = { ...y, ...options };
			({ x, y } = x);
		} else {
			if (options !== undefined || (y !== undefined && !isPlainObject(y))) {
				throw new ToolError(`${method}(point, options?) cannot mix point and numeric coordinates`);
			}
			if (y !== undefined && (method === "move" || method === "elementAt")) throw new ToolError(`${method}(point) takes no options`);
			options = y;
			({ x, y } = x);
		}
	}
	if (!Number.isFinite(x) || !Number.isFinite(y)) {
		throw new ToolError(`${method} needs two finite numbers (x, y) or {x, y} in the latest full screenshot of this same target.`);
	}
	return [x, y, options];
}

function pointerOptions(options) {
	const mapped = {};
	if (!options) return mapped;
	if ("button" in options && options.button !== undefined) mapped.button = options.button;
	if ("count" in options && options.count !== undefined) mapped.count = options.count;
	if ("modifiers" in options && options.modifiers !== undefined) mapped.modifiers = options.modifiers;
	if ("keys" in options && options.keys !== undefined) mapped.keys = options.keys;
	if (options.takeover !== undefined) mapped.takeover = options.takeover;
	return mapped;
}

function chordKeys(chord) {
	return typeof chord === "string"
		? chord
				.split("+")
				.map(key => key.trim())
				.filter(Boolean)
		: chord;
}

function validateKeys(value, label, options) {
	if (
		!Array.isArray(value) ||
		(!options?.allowEmpty && value.length === 0) ||
		value.some(key => typeof key !== "string" || !key.trim())
	) {
		throw new ToolError(`${label} requires a non-empty array of non-empty strings`);
	}
}

function validateHold(options) {
	if (
		!options ||
		typeof options.duration !== "number" ||
		!Number.isFinite(options.duration) ||
		options.duration < 0 ||
		options.duration > 100
	) {
		throw new ToolError("duration must be seconds in the range 0..100");
	}
}

function strictObject(value, allowed, label) {
	if (!value || typeof value !== "object" || Array.isArray(value) || Object.keys(value).some(key => !allowed.includes(key))) {
		throw new ToolError(`${label} must be an object with only: ${allowed.join(", ")}`);
	}
}

// Keep owner metadata, not live handles, titles or permission state. A worker
// restart or eviction invalidates the token; never fall back to a sibling.
const windowBindings = new Map();
function bindWindow({ id, pid, app }, sessionId) {
	const key = JSON.stringify([sessionId, id]);
	const prior = windowBindings.get(key);
	windowBindings.delete(key);
	if (!Number.isInteger(pid) || pid <= 0) return null;
	const token = prior?.pid === pid && prior.app === app ? prior.token : randomUUID();
	windowBindings.set(key, { id, pid, app, sessionId, token });
	if (windowBindings.size > 1024) windowBindings.delete(windowBindings.keys().next().value);
	return token;
}

function windowFailure(code, message, details = {}) {
	return Object.assign(new ToolError(message), {
		code,
		recovery: { scope: windowScope(), hint: "Refresh windows(); verify the intended window before retrying. Do not assume it closed.", ...details },
	});
}

function windowFilter(selector, sessionId) {
	if (selector == null) return {};
	const { id, pid, app, title, focused } = selector;
	if (Object.hasOwn(selector, "binding")) {
		const owner = Array.from(windowBindings.values()).find(entry => entry.token === selector.binding);
		if (!owner || owner.sessionId !== sessionId || Object.keys(selector).length !== 1) {
			throw windowFailure("stale_binding", "Unknown or invalid window binding; use {binding} alone from a fresh window in this session. Refresh windows() before retrying.");
		}
		return { id: owner.id, pid: owner.pid, exactApp: owner.app };
	}
	strictObject(selector, ["id", "pid", "app", "title", "focused"], "Window filter");
	if ((id !== undefined && !(typeof id === "string" && id.length) && !Number.isSafeInteger(id)) ||
		(pid !== undefined && (!Number.isInteger(pid) || pid <= 0 || pid > 0xffffffff)) ||
		(app !== undefined && typeof app !== "string") || (title !== undefined && typeof title !== "string") ||
		(focused !== undefined && typeof focused !== "boolean")) {
		throw new ToolError("Window filter expects {id?: string or integer, pid?: positive integer, app?: string, title?: string, focused?: boolean} or {binding}.");
	}
	return { id, pid, app: app?.toLocaleLowerCase(), title: title?.toLocaleLowerCase(), focused };
}

function matchesFilter(window, { id, pid, app, title, focused, exactApp }) {
	return (
		(id === undefined || window.id === String(id)) &&
		(pid === undefined || window.pid === pid) &&
		(exactApp === undefined || window.app === exactApp) &&
		(focused === undefined || window.focused === focused) &&
		(!app || window.app.toLocaleLowerCase().includes(app)) &&
		(!title || window.title.toLocaleLowerCase().includes(title))
	);
}

let windowSnapshotSeq = 0;

/** Lists windows and stamps the snapshot so resolution errors can be compared across calls and workers. */
async function listWindowSnapshot(session, signal, runtimeIdentity) {
	const listing = await nativeCall(signal, () => session.listWindows(true));
	return {
		...listing,
		seq: ++windowSnapshotSeq,
		at: new Date().toISOString(),
		worker: `${process.pid}/${nativeInstance.slice(0, 8)}`,
		runtime: runtimeIdentity ?? "unreported build",
	};
}

/** Explains what a window listing can see, so an absent window is not mistaken for a closed one. */
function windowScope() {
	return process.platform === "darwin"
		? "on-screen shareable windows only; hidden, minimized or other-Space windows may be absent"
		: "top-level windows the native backend reports; hidden or minimized windows may be absent";
}

function describeWindowSnapshot(snapshot) {
	const scope = windowScope();
	const completeness = snapshot.truncated
		? `truncated at ${snapshot.limit} windows; explicit window(id) lookup bypasses this listing cap`
		: "not truncated";
	return `(window snapshot #${snapshot.seq} at ${snapshot.at} from worker ${snapshot.worker} listed ${snapshot.windows.length} window(s); ${completeness}; runtime: ${snapshot.runtime}, ${process.version}; scope: ${scope}. windows() and window(filter) share this source; window(id) and window({id}) use targeted native lookup with the same safety filters; compare snapshot sequence, worker identity and runtime build when investigating changes.)`;
}

/** Points scripts that use the Eval-only `computer` global at the run-scope `desktop` facade. */
function hintWrongGlobal(error, desktopHandle) {
	if (error?.name === "ReferenceError" && error.message === "computer is not defined") {
		error.message +=
			"; direct computer run code uses the `desktop` global (for example `await desktop.windows()`). `computer.*` exists only in Eval code.";
	}
	if (error?.name === "TypeError" && error.message === "desktop.apps is not a function") {
		error.message += "; apps is a namespace. Use `await desktop.apps.list()` to list applications or `await desktop.windows()` for visible windows.";
	} else if (error?.name === "TypeError" && /\.bounds is not a function$/.test(error.message ?? "")) {
		error.message +=
			"; a window's `bounds` is a property (`win.bounds` → {x, y, width, height}); only elements have the method `await el.bounds()`.";
	} else if (error?.name === "TypeError" && /\.screenshot is not a function$/.test(error.message ?? "")) {
		error.message += "; screenshot() needs an awaited target, not a list, Promise, or serialized record. Use `const w = await desktop.window({ app: 'Calculator' }); await w.screenshot()` with the intended app, or `await (await desktop.window(record.id)).screenshot()` for a saved window ID.";
	} else if (error?.name === "TypeError") {
		hintHandleMethods(error, desktopHandle);
	}
	return error;
}

/** After `X.m is not a function`, lists the callable methods of each Dial handle type so a guessed name gets the real ones. */
function hintHandleMethods(error, desktopHandle) {
	const match = /^([\w$.]+)\.([\w$]+) is not a function$/.exec(error.message ?? "");
	if (!match) return;
	const groups = [
		["desktop", Object.keys(desktopHandle ?? {})],
		["window", WINDOW_METHODS],
		["element", ELEMENT_METHODS],
		["display", DISPLAY_METHODS],
	];
	error.message += `; if \`${match[1]}\` is a Dial handle, its methods are: ${groups.map(([kind, names]) => `${kind}: ${names.join(", ")}`).join("; ")}`;
}

function guardRun(context, method) {
	if (context.readOnly) throw new ToolError(`read-only run: '${method}' requires read_only: false`);
	throwIfAborted(context.signal);
}

/**
 * Keys follow focus, so a mis-aimed click makes later typing land in Dial's own composer and
 * submit it. `ownPids` are the Dial processes hosting this run.
 */
async function guardKeyboard(session, context, target, pid) {
	const own = context.snapshot.ownPids;
	if (!own?.length) return;
	let owner = pid;
	if (target === "desktop" || target.startsWith("display:")) {
		owner = (await nativeCall(context.signal, () => session.listWindows())).find(window => window.focused)?.pid;
	}
	if (own.includes(owner)) {
		throw new ToolError("Keyboard input refused: it would go to Dial's own window. Nothing was typed. Target the intended app's window: const w = await desktop.window({ app: '...' }).");
	}
}

function frameBytes(data) {
	return typeof data === "string" ? Buffer.from(data, "base64") : Buffer.from(data);
}

function untilAborted(signal, fn) {
	return new Promise((resolve, reject) => {
		if (signal.aborted) {
			reject(abortError(signal));
			return;
		}
		const onAbort = () => reject(abortError(signal));
		signal.addEventListener("abort", onAbort, { once: true });
		Promise.resolve()
			.then(() => {
				throwIfAborted(signal);
				return fn();
			})
			.then(
				value => {
					signal.removeEventListener("abort", onAbort);
					resolve(value);
				},
				error => {
					signal.removeEventListener("abort", onAbort);
					reject(error);
				},
			);
	});
}

async function sleep(ms, signal) {
	try {
		await delay(ms, undefined, { signal });
	} catch (error) {
		throwIfAborted(signal);
		throw error;
	}
}

/** Clone-safe output buffering: stream text joins the entries at the next push or on finish. */
class RunOutput {
	#displays = [];
	#textBuffer = "";

	pushText(chunk) {
		this.#textBuffer += chunk;
	}

	pushDisplay(output) {
		if (output.type === "image") {
			this.push({ type: "image", data: output.data, mimeType: output.mimeType });
			return;
		}
		if (output.type === "json") {
			this.push({ type: "text", text: safeJsonStringify(output.data) });
			return;
		}
		this.push({ type: "text", text: safeJsonStringify(output.event) });
	}

	push(entry) {
		this.#flush();
		this.#displays.push(entry);
	}

	finish() {
		this.#flush();
		return this.#displays;
	}

	#flush() {
		if (!this.#textBuffer) return;
		this.#displays.push({ type: "text", text: this.#textBuffer.replace(/\n$/, "") });
		this.#textBuffer = "";
	}
}

function safeJsonStringify(value) {
	try {
		return JSON.stringify(value, null, 2);
	} catch {
		return String(value);
	}
}

const MAX_INLINE_IMAGE_BYTES = 8 * 1024 * 1024;

/**
 * Keeps multi-screenshot runs within the host's 12 MB IPC frame cap by omitting
 * the oldest inline base64 image payloads first while preserving their text
 * summaries, disk paths, and the most recent inline screenshot(s).
 */
function fitDisplaysToFrame(displays, maxImageBytes = MAX_INLINE_IMAGE_BYTES) {
	let imageBytes = 0;
	let lastImageIndex = -1;
	for (let i = 0; i < displays.length; i++) {
		const entry = displays[i];
		if (entry?.type === "image" && typeof entry.data === "string") {
			imageBytes += entry.data.length;
			lastImageIndex = i;
		}
	}
	if (imageBytes <= maxImageBytes) return displays;
	const trimmed = displays.slice();
	for (let i = 0; i < trimmed.length && imageBytes > maxImageBytes; i++) {
		if (i === lastImageIndex) continue;
		const entry = trimmed[i];
		if (entry?.type === "image" && typeof entry.data === "string") {
			imageBytes -= entry.data.length;
			trimmed[i] = {
				type: "text",
				text: "[earlier inline screenshot omitted to stay within the response frame limit; full PNG path is listed above]",
			};
		}
	}
	return trimmed;
}

/** Passes a return value across the run boundary: structured-cloneable as-is, else JSON round-trip, else String. */
function cloneSafe(value) {
	if (value === undefined) return undefined;
	try {
		structuredClone(value);
		return value;
	} catch {}
	try {
		return JSON.parse(JSON.stringify(value));
	} catch {}
	return String(value);
}

const CELL_BUDGET_SLACK_MS = 1_000;
const DEFAULT_PREDICATE_TIMEOUT_MS = 30_000;

/** Effective `wait(predicate)` deadline strictly below the cell budget. */
function resolvePredicateTimeout(cellTimeoutMs, explicit) {
	const budgetBound = Math.max(1, cellTimeoutMs - CELL_BUDGET_SLACK_MS);
	if (explicit === 0 || explicit === Number.POSITIVE_INFINITY) return budgetBound;
	if (explicit !== undefined && Number.isFinite(explicit) && explicit > 0) return Math.min(explicit, budgetBound);
	return Math.min(DEFAULT_PREDICATE_TIMEOUT_MS, budgetBound);
}

/** Marks a promise observed so run-teardown rejections never reach the process-level handler. */
function markHandled(promise) {
	void promise.catch(() => undefined);
	return promise;
}

/** Run-scoped `wait()`: sleeps for a number of ms, or polls a predicate until truthy. */
function waitForRun(msOrPredicate, signal, opts) {
	return markHandled(
		(async () => {
			throwIfAborted(signal);
			if (typeof msOrPredicate === "number") {
				await sleep(msOrPredicate, signal);
				throwIfAborted(signal);
				return undefined;
			}
			if (typeof msOrPredicate !== "function") {
				throw new ToolError("wait(...) expects milliseconds (number) or a predicate function to poll");
			}
			const timeout =
				opts?.timeout !== undefined && Number.isFinite(opts.timeout) && opts.timeout > 0
					? opts.timeout
					: DEFAULT_PREDICATE_TIMEOUT_MS;
			const interval = Math.max(opts?.interval ?? 100, 10);
			const deadline = Date.now() + timeout;
			for (;;) {
				const value = await untilAborted(signal, async () => await msOrPredicate());
				throwIfAborted(signal);
				if (value) return value;
				if (Date.now() + interval > deadline) {
					throw new ToolError(`wait(predicate) timed out after ${timeout}ms — predicate never returned truthy`);
				}
				await sleep(interval, signal);
			}
		})(),
	);
}

/** Binds a long-lived scope facade to one run's abort signal. */
function bindRunFacade(target, signal) {
	const cache = new Map();
	return new Proxy(target, {
		get(current, prop) {
			throwIfAborted(signal);
			const cached = cache.get(prop);
			if (cached) return cached;
			const value = Reflect.get(current, prop, current);
			if (typeof value === "function") {
				const wrapped = (...args) => {
					throwIfAborted(signal);
					const result = Reflect.apply(value, current, args);
					if (result && typeof result === "object" && typeof Reflect.get(result, "then") === "function") {
						const wrappedPromise = markHandled(
							Promise.resolve(result).then(resolved => {
								throwIfAborted(signal);
								return resolved;
							}),
						);
						for (const key of Object.keys(result)) {
							if (typeof result[key] === "function") {
								wrappedPromise[key] = (...methodArgs) =>
									markHandled(
										Promise.resolve(result[key](...methodArgs)).then(resolved => {
											throwIfAborted(signal);
											return resolved;
										}),
									);
							}
						}
						return wrappedPromise;
					}
					throwIfAborted(signal);
					return result;
				};
				cache.set(prop, wrapped);
				return wrapped;
			}
			if (value && typeof value === "object") {
				// AbortSignals are native-branded; a Proxy cannot forward their internal slots.
				if (value instanceof AbortSignal) return value;
				const wrapped = bindRunFacade(value, signal);
				cache.set(prop, wrapped);
				return wrapped;
			}
			return value;
		},
	});
}

// ---------------------------------------------------------------------------
// Script runtime: per-run globals and compiled run body
// ---------------------------------------------------------------------------

function displayValue(value, hooks) {
	if (value === undefined) return;
	if (value !== null && typeof value === "object" && value.type === "image" && typeof value.data === "string" && typeof value.mimeType === "string") {
		hooks.onDisplay({ type: "image", data: value.data, mimeType: value.mimeType });
		return;
	}
	if (value === null || (typeof value !== "object" && typeof value !== "function")) {
		hooks.onText(`${String(value)}\n`);
		return;
	}
	try {
		hooks.onDisplay({ type: "json", data: structuredClone(value) });
	} catch {
		hooks.onText(`${Object.prototype.toString.call(value)}\n`);
	}
}

/** Per-run hooks and final-value slot, reached from the globals installed below. */
const runStore = new AsyncLocalStorage();

function warnOutsideRun(name) {
	process.stderr.write(`computer: ${name} called outside an active run\n`);
}

function emitText(prefix, args) {
	const run = runStore.getStore();
	if (!run) return warnOutsideRun("console");
	const text = `${prefix}${format(...args)}`;
	run.hooks.onText(text.endsWith("\n") ? text : `${text}\n`);
}

function consoleTable(...args) {
	const run = runStore.getStore();
	if (!run) return warnOutsideRun("console.table");
	const sink = new Writable({
		write(chunk, _encoding, callback) {
			run.hooks.onText(chunk.toString());
			callback();
		},
	});
	new Console({ stdout: sink, stderr: sink }).table(...args);
}

const runConsole = {
	log: (...args) => emitText("", args),
	info: (...args) => emitText("", args),
	debug: (...args) => emitText("", args),
	warn: (...args) => emitText("[warn] ", args),
	error: (...args) => emitText("[error] ", args),
	table: (...args) => consoleTable(...args),
};

// Per-run globals route to the active run's hooks; installed once per worker, like the prelude they replace.
Object.assign(globalThis, {
	console: runConsole,
	print: (...args) => emitText("", args),
	display: value => {
		const run = runStore.getStore();
		if (!run) return warnOutsideRun("display");
		displayValue(value, run.hooks);
	},
	tool: (name, args) => {
		const run = runStore.getStore();
		if (!run) throw new ToolError("no active computer run");
		return run.hooks.callTool(name, args);
	},
	__dial_set_final_expr__: value => {
		const run = runStore.getStore();
		if (!run) throw new ToolError("no active computer run");
		run.final = { value };
	},
});

const STATEMENT_KEYWORDS = new Set([
	"var", "let", "const", "function", "class", "if", "for", "while", "do", "switch", "try", "throw", "with", "debugger", "break", "continue",
]);
const CONTINUATION_BEFORE = new Set(["", "(", ",", "=", "+", "-", "*", "/", "%", "&", "|", "^", "!", "?", ":", ".", "<", ">", "[", "{", "~"]);
const CONTINUATION_AFTER = new Set([".", "?", ")", "]", ",", ":", "=", "+", "-", "*", "/", "%", "&", "|", "^", "<", ">"]);

/** Lexes JS into tokens. Templates split around `${ … }`; regex literals are chosen by the previous significant token. */
function tokenize(code) {
	const tokens = [];
	const braces = [];
	const n = code.length;
	let newline = false;
	let i = 0;
	const push = (t, v, s, e) => {
		const token = { t, v, s, e, nl: newline };
		newline = false;
		tokens.push(token);
		return token;
	};
	const readTemplate = from => {
		let j = from;
		while (j < n) {
			const c = code[j];
			if (c === "\\") j += 2;
			else if (c === "`") return { end: j + 1, open: false };
			else if (c === "$" && code[j + 1] === "{") return { end: j + 2, open: true };
			else j++;
		}
		return { end: n, open: false };
	};
	while (i < n) {
		const ch = code[i];
		if (ch === "\n" || ch === "\r" || ch === "\u2028" || ch === "\u2029") {
			newline = true;
			i++;
			continue;
		}
		if (/\s/.test(ch)) {
			i++;
			continue;
		}
		if (ch === "/" && code[i + 1] === "/") {
			const end = code.indexOf("\n", i);
			i = end === -1 ? n : end;
			continue;
		}
		if (ch === "/" && code[i + 1] === "*") {
			const end = code.indexOf("*/", i + 2);
			const stop = end === -1 ? n : end + 2;
			if (/[\n\r\u2028\u2029]/.test(code.slice(i, stop))) newline = true;
			i = stop;
			continue;
		}
		if (ch === '"' || ch === "'") {
			let j = i + 1;
			while (j < n && code[j] !== ch) j += code[j] === "\\" ? 2 : 1;
			const end = Math.min(j + 1, n);
			push("str", code.slice(i + 1, Math.min(j, n)), i, end);
			i = end;
			continue;
		}
		if (ch === "`") {
			const chunk = readTemplate(i + 1);
			const token = push("tpl", "", i, chunk.end);
			token.head = true;
			token.open = chunk.open;
			if (chunk.open) braces.push("tpl");
			i = chunk.end;
			continue;
		}
		if (ch === "}" && braces.at(-1) === "tpl") {
			braces.pop();
			const chunk = readTemplate(i + 1);
			const token = push("tpl", "", i, chunk.end);
			token.head = false;
			token.open = chunk.open;
			if (chunk.open) braces.push("tpl");
			i = chunk.end;
			continue;
		}
		IDENT_TOKEN_RE.lastIndex = i;
		const ident = IDENT_TOKEN_RE.exec(code);
		if (ident) {
			push("id", ident[0], i, i + ident[0].length);
			i += ident[0].length;
			continue;
		}
		if (/[0-9]/.test(ch) || (ch === "." && /[0-9]/.test(code[i + 1] ?? ""))) {
			NUMBER_TOKEN_RE.lastIndex = i;
			const num = NUMBER_TOKEN_RE.exec(code);
			push("num", num[0], i, i + num[0].length);
			i += num[0].length;
			continue;
		}
		if (ch === "/") {
			const prev = tokens.at(-1);
			const regexAllowed =
				!prev ||
				(prev.t === "p" && !")]}".includes(prev.v)) ||
				(prev.t === "id" && REGEX_AFTER_KEYWORDS.has(prev.v)) ||
				(prev.t === "tpl" && prev.open);
			const end = regexAllowed ? regexLiteralEnd(code, i) : -1;
			if (end !== -1) {
				push("re", code.slice(i, end), i, end);
				i = end;
				continue;
			}
		}
		push("p", ch, i, i + 1);
		if (ch === "{") braces.push("{");
		else if (ch === "}") braces.pop();
		i++;
	}
	return tokens;
}

function regexLiteralEnd(code, start) {
	let j = start + 1;
	let inClass = false;
	while (j < code.length) {
		const c = code[j];
		if (c === "\n" || c === "\r") return -1;
		if (c === "\\") {
			j += 2;
			continue;
		}
		if (inClass) {
			if (c === "]") inClass = false;
		} else if (c === "[") inClass = true;
		else if (c === "/") {
			j++;
			while (j < code.length && /[\w$]/.test(code[j])) j++;
			return j;
		}
		j++;
	}
	return -1;
}

function isPunct(tok, v) {
	return tok?.t === "p" && tok.v === v;
}

function isWord(tok, v) {
	return tok?.t === "id" && tok.v === v;
}

function tokenOpens(tok) {
	if (tok.t === "p") return tok.v === "(" || tok.v === "[" || tok.v === "{" ? 1 : 0;
	if (tok.t === "tpl") return tok.open ? 1 : 0;
	return 0;
}

function tokenCloses(tok) {
	if (tok.t === "p") return tok.v === ")" || tok.v === "]" || tok.v === "}" ? 1 : 0;
	if (tok.t === "tpl") return tok.head ? 0 : 1;
	return 0;
}

function continuesStatement(prev, tok) {
	const before = prev.t === "p" ? prev.v : "id";
	return CONTINUATION_BEFORE.has(before) || (tok.t === "p" && CONTINUATION_AFTER.has(tok.v));
}

/** Top-level statements as token index ranges. `last` is inclusive and keeps a trailing `;`. */
function topLevelStatements(tokens) {
	const statements = [];
	let depth = 0;
	let first = 0;
	for (let k = 0; k < tokens.length; k++) {
		const tok = tokens[k];
		const prev = tokens[k - 1];
		if (k > 0 && depth === 0 && (isPunct(prev, ";") || (tok.nl && !continuesStatement(prev, tok)))) {
			statements.push({ first, last: k - 1 });
			first = k;
		}
		depth += tokenOpens(tok) - tokenCloses(tok);
	}
	if (tokens.length > 0) statements.push({ first, last: tokens.length - 1 });
	return statements;
}

/** Start offsets of top-level statements: after `;`, or at a newline that ends a statement (ASI). */
function topLevelStatementStarts(code) {
	const tokens = tokenize(code);
	const starts = [0];
	for (const st of topLevelStatements(tokens)) if (st.first > 0) starts.push(tokens[st.first].s);
	return starts;
}

/** Rewrites the trailing statement into a final-value capture. Null when nothing is captured. */
function rewriteFinalExpression(code) {
	const starts = topLevelStatementStarts(code);
	for (let k = starts.length - 1; k >= 0; k--) {
		const end = k + 1 < starts.length ? starts[k + 1] : code.length;
		const statement = code.slice(starts[k], end).trim().replace(/;+$/, "").trim();
		if (!statement) continue;
		const prefix = code.slice(0, starts[k]);
		const suffix = code.slice(end);
		const keyword = /^[A-Za-z_$][\w$]*/.exec(statement)?.[0] ?? "";
		if (keyword === "return") {
			const expr = statement.slice("return".length).trim();
			return expr ? `${prefix}__dial_set_final_expr__((${expr}));${suffix}` : null;
		}
		if (STATEMENT_KEYWORDS.has(keyword) || statement.startsWith("{")) return null;
		if (keyword === "async" && /^async\s+function\b/.test(statement)) return null;
		if (keyword === "import" && !/^import\s*[(.]/.test(statement)) return null;
		return `${prefix}__dial_set_final_expr__((${statement}));${suffix}`;
	}
	return null;
}

function isScriptSource(source) {
	try {
		new vm.Script(source);
		return true;
	} catch {
		return false;
	}
}

function compiles(source) {
	if (isScriptSource(source)) return true;
	try {
		new AsyncFunction(source);
		return true;
	} catch {
		return false;
	}
}

const IDENT_TOKEN_RE = /[\p{ID_Start}$_][\p{ID_Continue}$\u200c\u200d]*/uy;
const NUMBER_TOKEN_RE = /(?:0[xXoObB][\da-fA-F_]+n?|(?:\d[\d_]*\.?[\d_]*|\.\d[\d_]*)(?:[eE][+-]?\d+)?n?)/y;
const REGEX_AFTER_KEYWORDS = new Set(["return", "typeof", "instanceof", "in", "of", "new", "delete", "void", "throw", "case", "do", "else", "yield", "await"]);
const LOCAL_SPECIFIER_RE = /^(\.{1,2}(\/|$)|\/)/;
const WINDOWS_DRIVE_RE = /^[A-Za-z]:[\\/]/;
const LOCAL_MODULE_EXTENSIONS = new Set([".js", ".jsx", ".mjs", ".ts", ".tsx", ".mts"]);
const MODULE_PROBE_EXTENSIONS = [".ts", ".tsx", ".mts", ".js", ".mjs", ".cjs"];
// Dynamic import() calls are routed through the session-cwd helper; falls back to native import() in foreign realms.
const DYNAMIC_IMPORT_CALLEE = '(typeof __dial_import__ === "function" ? __dial_import__ : (s, o) => import(s, o))';
// Same gate as the TypeScript-detection heuristic: only code matching a type-only construct goes through the TypeScript stripper.
const LOOKS_LIKE_TS = /(?:\bimport\s+type\b|\bexport\s+type\b|\b(?:import|export)\s*\{[^}\n]*\btype\s+\w|\binterface\s+\w|\btype\s+\w+\s*=|\b(?:as|satisfies)\s+(?:[A-Z]|\bconst\b)|:\s*(?:string|number|boolean|any|unknown|void|never|object|[A-Z]\w*)\b|<\s*[A-Z]\w*\s*[,>])/;

/** Strips TypeScript syntax with Node's built-in stripper; returns the input unchanged when it fails to transpile. */
function stripTypeScript(code, options = {}) {
	if (!options.force && !LOOKS_LIKE_TS.test(code)) return code;
	if (typeof nodeModule.stripTypeScriptTypes !== "function") {
		throw new ToolError(`TypeScript syntax requires Node 22.13+ (module.stripTypeScriptTypes); running ${process.version}`);
	}
	try {
		return nodeModule.stripTypeScriptTypes(code, { mode: "transform" });
	} catch (error) {
		if (options.force) throw new ToolError(`cannot strip TypeScript from ${options.file ?? "module"}: ${error.message}`);
		return code;
	}
}

/** Applies non-overlapping token-range edits; insertions at the same offset keep their push order. */
function applyEdits(code, edits) {
	if (edits.length === 0) return code;
	edits.sort((a, b) => a.s - b.s);
	let out = "";
	let at = 0;
	for (const edit of edits) {
		out += code.slice(at, edit.s) + edit.text;
		at = edit.e;
	}
	return out + code.slice(at);
}

function isRestToken(tokens, p) {
	return isPunct(tokens[p], ".") && isPunct(tokens[p + 1], ".") && isPunct(tokens[p + 2], ".");
}

/** Skips an expression from `p` until a depth-0 token in `stops` or `limit`. */
function skipExpression(tokens, p, stops, limit) {
	let depth = 0;
	while (p < limit) {
		const tok = tokens[p];
		if (depth === 0 && tok.t === "p" && stops.includes(tok.v)) return p;
		depth += tokenOpens(tok) - tokenCloses(tok);
		p++;
	}
	return p;
}

/** Binding names of the pattern starting at token `k`; `end` is the index after the pattern. */
function bindingPattern(tokens, k) {
	const tok = tokens[k];
	if (tok?.t === "id") return { names: [tok.v], end: k + 1 };
	const names = [];
	let p = k + 1;
	if (isPunct(tok, "[")) {
		while (p < tokens.length && !isPunct(tokens[p], "]")) {
			if (isPunct(tokens[p], ",")) {
				p++;
				continue;
			}
			if (isRestToken(tokens, p)) p += 3;
			const sub = bindingPattern(tokens, p);
			names.push(...sub.names);
			p = Math.max(sub.end, p + 1);
			if (isPunct(tokens[p], "=")) p = skipExpression(tokens, p + 1, [",", "]"], tokens.length);
		}
		return { names, end: p + 1 };
	}
	if (isPunct(tok, "{")) {
		while (p < tokens.length && !isPunct(tokens[p], "}")) {
			if (isPunct(tokens[p], ",")) {
				p++;
				continue;
			}
			if (isRestToken(tokens, p)) {
				const sub = bindingPattern(tokens, p + 3);
				names.push(...sub.names);
				p = Math.max(sub.end, p + 4);
				continue;
			}
			const key = tokens[p];
			if (isPunct(key, "[")) p = skipExpression(tokens, p + 1, ["]"], tokens.length) + 1;
			else p++;
			if (isPunct(tokens[p], ":")) {
				const sub = bindingPattern(tokens, p + 1);
				names.push(...sub.names);
				p = Math.max(sub.end, p + 1);
			} else if (key.t === "id") names.push(key.v);
			if (isPunct(tokens[p], "=")) p = skipExpression(tokens, p + 1, [",", "}"], tokens.length);
		}
		return { names, end: p + 1 };
	}
	return { names, end: k };
}

/** Publishes a top-level const/let/var declaration as globalThis assignments; returns replacement text and pushes bound names. */
function publishedDeclaration(code, tokens, keyword, start, limit, names) {
	const parts = [];
	let p = start;
	while (p < limit) {
		const pattern = bindingPattern(tokens, p);
		const patternStart = p;
		names.push(...pattern.names);
		p = pattern.end;
		let init = null;
		if (isPunct(tokens[p], "=")) {
			const from = p + 1;
			p = skipExpression(tokens, from, [","], limit);
			init = code.slice(tokens[from].s, tokens[p - 1].e);
		}
		if (tokens[patternStart].t === "id") {
			const name = JSON.stringify(pattern.names[0]);
			if (init !== null) parts.push(`globalThis[${name}] = (${init});`);
			else if (keyword === "let") parts.push(`globalThis[${name}] = undefined;`);
		} else if (init !== null) {
			const target = code.slice(tokens[patternStart].s, tokens[pattern.end - 1].e);
			parts.push(`;(${target} = (${init}));`);
		}
		if (isPunct(tokens[p], ",")) p++;
		else break;
	}
	return parts.join(" ");
}

/** Demotes top-level lexical bindings. Sync: const/let become var and class becomes var. Publish: bindings are stored on globalThis. */
function demoteTopLevelLexicals(code, publish) {
	const tokens = tokenize(code);
	const statements = topLevelStatements(tokens);
	const edits = [];
	const names = [];
	const hoisted = [];
	let insertAt = 0;
	let directives = true;
	for (const st of statements) {
		const first = tokens[st.first];
		const hasSemi = isPunct(tokens[st.last], ";");
		const lastNoSemi = hasSemi ? st.last - 1 : st.last;
		if (directives) {
			if (first.t === "str" && lastNoSemi === st.first) insertAt = tokens[st.last].e;
			else directives = false;
		}
		const segStart = first.s;
		const segEnd = tokens[lastNoSemi].e;
		const keyword = first.t === "id" ? first.v : "";
		if (keyword === "const" || keyword === "let" || keyword === "var") {
			if (!publish) {
				if (keyword !== "var") edits.push({ s: first.s, e: first.e, text: "var" });
				continue;
			}
			const text = publishedDeclaration(code, tokens, keyword, st.first + 1, lastNoSemi + 1, names);
			edits.push({ s: segStart, e: tokens[st.last].e, text });
		} else if (keyword === "class") {
			const nameTok = tokens[st.first + 1];
			if (nameTok?.t !== "id") continue;
			if (!publish) {
				edits.push({ s: first.s, e: first.e, text: `var ${nameTok.v} = class` });
				if (!hasSemi) edits.push({ s: tokens[st.last].e, e: tokens[st.last].e, text: ";" });
			} else {
				names.push(nameTok.v);
				const segment = code.slice(segStart, segEnd);
				edits.push({ s: segStart, e: tokens[st.last].e, text: `globalThis[${JSON.stringify(nameTok.v)}] = (${segment});` });
			}
		} else if (publish && (keyword === "function" || (keyword === "async" && isWord(tokens[st.first + 1], "function")))) {
			let nameIdx = st.first + (keyword === "async" ? 2 : 1);
			if (isPunct(tokens[nameIdx], "*")) nameIdx++;
			const nameTok = tokens[nameIdx];
			if (nameTok?.t !== "id") continue;
			names.push(nameTok.v);
			const expression = code.slice(segStart, nameTok.s) + code.slice(nameTok.e, segEnd);
			hoisted.push(`globalThis[${JSON.stringify(nameTok.v)}] = (${expression});`);
			edits.push({ s: segStart, e: tokens[st.last].e, text: "" });
		}
	}
	if (!publish) return applyEdits(code, edits);
	const prelude = [...new Set(names)].map(name => `if (!(${JSON.stringify(name)} in globalThis)) globalThis[${JSON.stringify(name)}] = undefined;`);
	const head = [...prelude, ...hoisted].join("\n");
	if (head) edits.unshift({ s: insertAt, e: insertAt, text: `${head}\n` });
	return applyEdits(code, edits);
}

/** Parses one static import declaration whose `import` token is at index `k`; null when the syntax is not recognized. */
function parseImportDeclaration(tokens, k) {
	let p = k + 1;
	let defaultName;
	let namespaceName;
	const namedPairs = [];
	let source;
	if (tokens[p]?.t === "str") {
		source = tokens[p];
		p++;
	} else {
		if (tokens[p]?.t === "id") {
			defaultName = tokens[p].v;
			p++;
			if (isPunct(tokens[p], ",")) p++;
		}
		if (isPunct(tokens[p], "*")) {
			if (!isWord(tokens[p + 1], "as") || tokens[p + 2]?.t !== "id") return null;
			namespaceName = tokens[p + 2].v;
			p += 3;
		} else if (isPunct(tokens[p], "{")) {
			p++;
			for (;;) {
				if (isPunct(tokens[p], "}")) {
					p++;
					break;
				}
				const first = tokens[p];
				if (first?.t !== "id" && first?.t !== "str") return null;
				p++;
				let local = first.v;
				if (isWord(tokens[p], "as")) {
					if (tokens[p + 1]?.t !== "id") return null;
					local = tokens[p + 1].v;
					p += 2;
				} else if (first.t === "str") return null;
				const imported = first.t === "str" ? JSON.stringify(first.v) : first.v;
				namedPairs.push([imported, local]);
				if (isPunct(tokens[p], ",")) p++;
				else if (!isPunct(tokens[p], "}")) return null;
			}
		}
		if (!isWord(tokens[p], "from") || tokens[p + 1]?.t !== "str") return null;
		source = tokens[p + 1];
		p += 2;
	}
	const attributes = [];
	if ((isWord(tokens[p], "with") || isWord(tokens[p], "assert")) && isPunct(tokens[p + 1], "{")) {
		p += 2;
		for (;;) {
			if (isPunct(tokens[p], "}")) {
				p++;
				break;
			}
			const key = tokens[p];
			if (key?.t !== "id" && key?.t !== "str") return null;
			if (!isPunct(tokens[p + 1], ":") || tokens[p + 2]?.t !== "str") return null;
			attributes.push(`${key.t === "str" ? JSON.stringify(key.v) : key.v}: ${JSON.stringify(tokens[p + 2].v)}`);
			p += 3;
			if (isPunct(tokens[p], ",")) p++;
		}
	}
	const last = isPunct(tokens[p], ";") ? p : p - 1;
	const text = importStatementText(importCallSource(source.v, attributes), defaultName, namespaceName, namedPairs);
	return { index: last, end: tokens[last].e, text };
}

/** Rewrites static imports and dynamic import() calls so they resolve through the session loader; strings, templates, and comments are untouched. */
function rewriteImports(code) {
	if (!code.includes("import")) return code;
	const tokens = tokenize(code);
	const edits = [];
	for (let k = 0; k < tokens.length; k++) {
		const tok = tokens[k];
		if (!isWord(tok, "import") || isPunct(tokens[k - 1], ".")) continue;
		if (isPunct(tokens[k + 1], "(")) {
			edits.push({ s: tok.s, e: tok.e, text: DYNAMIC_IMPORT_CALLEE });
			continue;
		}
		const prev = tokens[k - 1];
		const atStatementStart = !prev || isPunct(prev, ";") || isPunct(prev, "{") || isPunct(prev, "}") || tok.nl;
		if (!atStatementStart || isPunct(tokens[k + 1], ".")) continue;
		const decl = parseImportDeclaration(tokens, k);
		if (!decl) continue;
		edits.push({ s: tok.s, e: decl.end, text: decl.text });
		k = decl.index;
	}
	return applyEdits(code, edits);
}

/** Replaces the specifier of each static import/export-from in a module with `mapSpec(specifier)`. */
function rewriteStaticSpecifiers(code, mapSpec) {
	const tokens = tokenize(code);
	const edits = [];
	for (let k = 1; k < tokens.length; k++) {
		const tok = tokens[k];
		if (tok.t !== "str") continue;
		if (!isWord(tokens[k - 1], "from") && !isWord(tokens[k - 1], "import")) continue;
		edits.push({ s: tok.s, e: tok.e, text: JSON.stringify(mapSpec(tok.v)) });
	}
	return applyEdits(code, edits);
}

/** Rewrites `import.meta` to a literal object and dynamic import() to a loader bound to the module's directory. */
function rewriteModuleSyntax(code, meta, dir) {
	const tokens = tokenize(code);
	const edits = [];
	for (let k = 0; k < tokens.length; k++) {
		const tok = tokens[k];
		if (!isWord(tok, "import") || isPunct(tokens[k - 1], ".")) continue;
		if (isPunct(tokens[k + 1], "(")) {
			edits.push({ s: tok.s, e: tok.e, text: `__dial_import_from__.bind(null, ${JSON.stringify(dir)})` });
		} else if (isPunct(tokens[k + 1], ".") && isWord(tokens[k + 2], "meta")) {
			edits.push({ s: tok.s, e: tokens[k + 2].e, text: `(${JSON.stringify(meta)})` });
		}
	}
	return applyEdits(code, edits);
}

let moduleRoot;

/** Per-process root holding materialized module graphs; removed on exit. */
function moduleRootDir() {
	if (!moduleRoot) {
		moduleRoot = mkdtempSync(path.join(os.tmpdir(), "dial-computer-modules-"));
		process.once("exit", () => rmSync(moduleRoot, { recursive: true, force: true }));
	}
	return moduleRoot;
}

function isManagedLocalModule(file) {
	return LOCAL_MODULE_EXTENSIONS.has(path.extname(file)) && !file.split(path.sep).includes("node_modules");
}

function resolveModuleFile(candidate) {
	const typed = candidate.replace(/\.[cm]?js$/, "");
	const attempts = [
		candidate,
		...MODULE_PROBE_EXTENSIONS.map(ext => candidate + ext),
		...MODULE_PROBE_EXTENSIONS.map(ext => path.join(candidate, `index${ext}`)),
	];
	if (typed !== candidate) attempts.push(`${typed}.ts`, `${typed}.tsx`, `${typed}.mts`);
	for (const attempt of attempts) {
		try {
			if (statSync(attempt).isFile()) return attempt;
		} catch {
			// Not a candidate; try the next one.
		}
	}
	return candidate;
}

const ESM_CONDITIONS = new Set(["import", "node", "default"]);

/** First ESM-matching target of a package `exports` value; null when no condition matches. */
function resolveConditionalTarget(target) {
	if (typeof target === "string") return target;
	if (Array.isArray(target)) {
		for (const option of target) {
			const resolved = resolveConditionalTarget(option);
			if (resolved) return resolved;
		}
		return null;
	}
	if (target === null || typeof target !== "object") return null;
	for (const [condition, value] of Object.entries(target)) {
		if (!ESM_CONDITIONS.has(condition)) continue;
		const resolved = resolveConditionalTarget(value);
		if (resolved) return resolved;
	}
	return null;
}

/** Resolves a package `exports` subpath (".", "./feature") under ESM conditions, including `*` patterns. */
function resolveExportsSubpath(exportsField, subpath) {
	const isSubpathMap =
		typeof exportsField === "object" &&
		exportsField !== null &&
		!Array.isArray(exportsField) &&
		Object.keys(exportsField).some(key => key.startsWith("."));
	const map = isSubpathMap ? exportsField : { ".": exportsField };
	if (Object.hasOwn(map, subpath)) return resolveConditionalTarget(map[subpath]);
	for (const [key, value] of Object.entries(map)) {
		const star = key.indexOf("*");
		if (star === -1) continue;
		const prefix = key.slice(0, star);
		const suffix = key.slice(star + 1);
		if (subpath.length < prefix.length + suffix.length || !subpath.startsWith(prefix) || !subpath.endsWith(suffix)) continue;
		const match = subpath.slice(prefix.length, subpath.length - suffix.length);
		const target = resolveConditionalTarget(value);
		return target === null ? null : target.replaceAll("*", match);
	}
	return null;
}

/** Resolves a bare specifier from `baseDir`: ESM `exports` first, then CJS resolution for packages with no `exports`. */
function resolvePackageFile(specifier, baseDir) {
	const segments = specifier.split("/");
	const name = specifier.startsWith("@") ? segments.slice(0, 2).join("/") : segments[0];
	const subpath = `.${specifier.slice(name.length)}`;
	for (let dir = path.resolve(baseDir); ; dir = path.dirname(dir)) {
		const pkgDir = path.join(dir, "node_modules", name);
		const manifest = path.join(pkgDir, "package.json");
		if (existsSync(manifest)) {
			const pkg = JSON.parse(readFileSync(manifest, "utf8"));
			if (pkg.exports !== undefined) {
				const target = resolveExportsSubpath(pkg.exports, subpath);
				if (target === null) throw new ToolError(`'${specifier}' is not exported for import by ${name}`);
				return path.join(pkgDir, target);
			}
			return resolveModuleFile(subpath === "." ? path.join(pkgDir, pkg.main ?? "index.js") : path.join(pkgDir, subpath));
		}
		if (path.dirname(dir) === dir) break;
	}
	try {
		return createRequire(path.join(baseDir, "[module]")).resolve(specifier);
	} catch (error) {
		throw new ToolError(`cannot resolve '${specifier}' from ${baseDir}: ${error.message}`);
	}
}

/** Maps a specifier from `baseDir` to a managed local module file, or to an external URL that Node loads natively. */
function resolveSpecifierTarget(specifier, baseDir) {
	if (specifier.startsWith("node:") || specifier.startsWith("data:") || specifier.startsWith("http:") || specifier.startsWith("https:") || isBuiltin(specifier)) {
		return { external: specifier };
	}
	let file;
	if (specifier.startsWith("file:")) {
		file = fileURLToPath(specifier);
	} else if (LOCAL_SPECIFIER_RE.test(specifier) || specifier.startsWith("~/") || WINDOWS_DRIVE_RE.test(specifier)) {
		const expanded = specifier.startsWith("~/") ? path.join(os.homedir(), specifier.slice(2)) : specifier;
		file = resolveModuleFile(path.resolve(baseDir, expanded));
	} else {
		file = resolvePackageFile(specifier, baseDir);
	}
	return isManagedLocalModule(file) ? { file } : { external: pathToFileURL(file).href };
}

/** Reads one managed module: its source (TypeScript stripped) and the target of each static specifier. */
function readModuleNode(file) {
	const raw = readFileSync(file, "utf8");
	const source = /\.(?:ts|tsx|mts)$/.test(file) ? stripTypeScript(raw, { force: true, file }) : raw;
	const dir = path.dirname(file);
	const specifiers = new Set();
	rewriteStaticSpecifiers(source, spec => {
		specifiers.add(spec);
		return spec;
	});
	const targets = new Map([...specifiers].map(spec => [spec, resolveSpecifierTarget(spec, dir)]));
	return { source, targets };
}

/**
 * Materializes the whole module graph reachable from `entry` into one directory named by the graph's content. Edits
 * anywhere in the graph produce a new directory, so every module re-evaluates on the next run; an unchanged graph reuses
 * its directory and keeps its instances. Relative specifiers let Node link cycles natively.
 */
function materializeModuleGraph(entry) {
	const nodes = new Map();
	const pending = [entry];
	while (pending.length > 0) {
		const file = pending.pop();
		if (nodes.has(file)) continue;
		const node = readModuleNode(file);
		nodes.set(file, node);
		for (const target of node.targets.values()) if (target.file) pending.push(target.file);
	}
	const files = [...nodes.keys()].sort();
	const names = new Map(files.map((file, index) => [file, `m${index}.mjs`]));
	const bodies = files.map(file => {
		const node = nodes.get(file);
		const dir = path.dirname(file);
		const linked = rewriteStaticSpecifiers(node.source, spec => {
			const target = node.targets.get(spec);
			return target.file ? `./${names.get(target.file)}` : target.external;
		});
		const href = pathToFileURL(file).href;
		const withSyntax = rewriteModuleSyntax(linked, { url: href, path: file, dir }, dir);
		return [
			`const require = globalThis.__dial_get_require__(${JSON.stringify(href)});`,
			`const __filename = ${JSON.stringify(file)};`,
			`const __dirname = ${JSON.stringify(dir)};`,
			withSyntax,
		].join("\n");
	});
	const digest = createHash("sha256");
	for (const body of bodies) digest.update(body).update("\0");
	const graphDir = path.join(moduleRootDir(), digest.digest("hex"));
	if (!existsSync(graphDir)) {
		const staging = mkdtempSync(path.join(moduleRootDir(), "stage-"));
		files.forEach((file, index) => writeFileSync(path.join(staging, `m${index}.mjs`), bodies[index]));
		renameSync(staging, graphDir);
	}
	return pathToFileURL(path.join(graphDir, names.get(entry))).href;
}

/** Imports a specifier relative to `baseDir`; managed local graphs are materialized per call so edits take effect. */
async function importFrom(baseDir, specifier, options) {
	const target = resolveSpecifierTarget(String(specifier), baseDir);
	return import(target.file ? materializeModuleGraph(target.file) : target.external, options);
}

Object.assign(globalThis, {
	__dial_import__: (specifier, options) => importFrom(process.cwd(), specifier, options),
	__dial_import_from__: (dir, specifier, options) => importFrom(dir, specifier, options),
	__dial_get_require__: href => createRequire(fileURLToPath(href)),
});

class ComputerRuntime {
	#scope = {};

	setRunScope(scope) {
		this.#scope = scope;
		Object.assign(globalThis, scope);
	}

	/** The `{ desktop, wait, assert }` object that `fn` receives as its first argument. */
	runScope() {
		return this.#scope;
	}

	/** Sync code runs as indirect eval (completion value); code with top-level await/return runs as an async body. */
	async run(code, filename, hooks) {
		const state = { hooks, final: undefined };
		return await runStore.run(state, async () => {
			const stripped = stripTypeScript(code);
			const finalRewritten = rewriteFinalExpression(stripped);
			const returned = finalRewritten !== null && compiles(rewriteImports(finalRewritten));
			const imported = rewriteImports(returned ? finalRewritten : stripped);
			// Rewriting a top-level return can make `await (...)` parse as a
			// synchronous call to an identifier named await. Preserve the original
			// source's requirement for an async body (including generated fn runs).
			const publish = !isScriptSource(rewriteImports(stripped)) || !isScriptSource(imported);
			const source = demoteTopLevelLexicals(imported, publish);
			const body = `${source}\n//# sourceURL=${filename}`;
			const value = publish ? await new AsyncFunction(body)() : (0, eval)(body);
			const awaited = await value;
			if (returned && state.final !== undefined) return await state.final.value;
			return awaited;
		});
	}
}

// ---------------------------------------------------------------------------
// Desktop object model exposed to scripts
// ---------------------------------------------------------------------------

function captureCaps(context, options) {
	const { captureMaxWidth, captureMaxHeight } = context.snapshot;
	return options?.preview === true
		? { maxWidth: Math.min(1280, captureMaxWidth), maxHeight: Math.min(896, captureMaxHeight) }
		: { maxWidth: captureMaxWidth, maxHeight: captureMaxHeight };
}

async function captureScreenshot(session, getContext, target, options, region, window) {
	const context = getContext();
	const caps = captureCaps(context, options);
	const frame = await nativeCall(context.signal, () =>
		region === undefined ? session.capture(target, caps) : session.captureRegion(target, region, caps),
	);
	return await emitScreenshot(context, frame, options, window);
}

async function emitScreenshot(context, frame, options, window) {
	// Native frames already carry base64. Keep display-only previews in memory;
	// silent captures (including locate) and ordinary screenshots still need a path.
	const preview = options?.preview === true && !options.silent;
	const destination = preview ? undefined : path.join(os.tmpdir(), `dial-computer-${randomUUID()}.png`);
	if (destination) await fsp.writeFile(destination, frameBytes(frame.data));
	throwIfAborted(context.signal);
	const result = {
		...(destination ? { path: destination } : {}),
		target: frame.target,
		width: frame.width,
		height: frame.height,
		coordinateWidth: frame.coordinateWidth,
		coordinateHeight: frame.coordinateHeight,
		...(frame.region ? { region: frame.region } : {}),
		...(frame.changed !== undefined ? { changed: frame.changed } : {}),
		...(frame.changeRatio !== undefined ? { changeRatio: frame.changeRatio } : {}),
		...(frame.fingerprint !== undefined ? { fingerprint: frame.fingerprint } : {}),
	};
	const scaled = frame.width !== frame.sourceWidth || frame.height !== frame.sourceHeight;
	if (destination) context.screenshots.push({
		...result,
		sourceWidth: frame.sourceWidth,
		sourceHeight: frame.sourceHeight,
	});
	if (!options?.silent) {
		// A full frame of the input target (or the desktop) means the script looked at the result.
		if (!frame.region && (frame.target === context.pendingInput || frame.target === "desktop")) context.pendingInput = undefined;
		const dimensions = `${frame.width}×${frame.height}${scaled ? ` (scaled from ${frame.sourceWidth}×${frame.sourceHeight})` : ""}`;
		const coordinates = `coordinateWidth=${frame.coordinateWidth} coordinateHeight=${frame.coordinateHeight}`;
		const label = window && window.id === frame.target && window.id !== "desktop" && !window.id.startsWith("display:")
			? `${frame.target} (app=${JSON.stringify(window.app)}, title=${JSON.stringify(window.title)})`
			: frame.target;
		const data = typeof frame.data === "string" ? frame.data : frameBytes(frame.data).toString("base64");
		const previous = context.lastPreview;
		const key = preview ? JSON.stringify(result) : undefined;
		context.lastPreview = preview ? { key, data } : undefined;
		const skipUnchanged = options?.skipUnchanged === true && frame.changed === false;
		const unchanged = skipUnchanged || (preview && previous?.key === key && previous.data === data);
		if (unchanged) result.unchanged = true;
		const suffix = skipUnchanged
			? " (unchanged frame; image omitted)"
			: destination
				? ` → ${destination}`
				: unchanged
					? " (unchanged preview)"
					: " (preview)";
		context.output.push({
			type: "text",
			text: frame.region
				? `zoom ${label} ${dimensions}; region=${JSON.stringify(frame.region)}; ${coordinates}; use the base full screenshot coordinates for input, not zoom pixels${suffix}`
				: `screenshot ${label} ${dimensions}; ${coordinates}${suffix}`,
		});
		if (!unchanged) context.output.push({
			type: "image",
			data,
			mimeType: "image/png",
			detail: "original",
		});
	}
	return result;
}

/**
 * Ask the configured `grounding` model where `description` is. Takes a silent full screenshot of the
 * target, which becomes the input frame, and returns a point in its pixels; nothing is clicked.
 */
async function locateTarget(session, getContext, target, description) {
	if (typeof description !== "string" || !description.trim()) {
		throw new ToolError("locate requires a description of the element, e.g. locate(\"the Save button\")");
	}
	const context = getContext();
	const shot = await captureScreenshot(session, getContext, target, { silent: true });
	throwIfAborted(context.signal);
	const point = await context.callTool("grounding.locate", { path: shot.path, description });
	throwIfAborted(context.signal);
	const result = { x: point.x, y: point.y, width: shot.width, height: shot.height, target, model: point.model };
	context.output.push({
		type: "text",
		text: `locate ${JSON.stringify(description)} → (${result.x}, ${result.y}) in the ${shot.width}×${shot.height} screenshot of ${target} [${point.model}]; this screenshot is now the input frame`,
	});
	return result;
}

function desktopHelp(topic) {
	const signatures = {
		window: [
			"desktop.windows({app?, title?, id?, pid?, focused?})",
			"desktop.window(id | filter | {binding})",
			"win.setBounds({x?, y?, width?, height?})",
			"win.moveTo(x, y)",
			"win.resize(width, height)",
			"win.minimize() / win.maximize() / win.restore() / win.close()",
			"win.dialogs()",
			"win.selectPath(path, {confirm?, takeover?})",
			"win.batch(steps, {takeover?, stopOnDialog?})",
			"win.waitUntil({ax?, axGone?, text?, changed?, settled?, dialog?}, {timeoutMs?, pollMs?, settleMs?})",
			"desktop.apps.list({query?, runningOnly?})",
			"desktop.apps.open(idOrName, options?)",
			"desktop.apps.quit(idOrNameOrPid, {force?})",
			"desktop.openUrl(url) / desktop.openPath(path)",
		],
		browser: ["desktop.browser.capabilities()", "desktop.browser.tabs({app, windowId?, titleContains?, urlContains?}) → {tabs, issues}", "(await desktop.ref(tab.ref)).activate(options?)"],
		ax: [
			"win.ax({format: 'json', all?, maxDepth?, maxNodes?})",
			"win.observe({annotate: true})",
			"win.ocr() / win.findText(query, {caseSensitive?})",
			"win.axQuery(query) → nodes",
			"win.find({role?, title?, value?, limit?}) → elements",
			"el.fill(text, {takeover?, submit?})",
			"el.scrollIntoView({maxSteps?, takeover?})",
			"(await desktop.ref(ref)).activate({expect?: {...}, fallback?: 'click'})",
			"el.actions()",
			"el.value()",
			"el.attributes()",
		],
		pointer: [
			"desktop.cursorPosition() → {x, y}",
			"target.screenshot({preview?, annotate?, skipUnchanged?})",
			"target.click(x, y, options?) or target.click({x, y}, options?)",
			"target.mouseDown(x, y, options?) / target.mouseUp(x, y, options?)",
			"target.keyDown(key, options?) / target.keyUp(key, options?)",
			"target.paste(text, {takeover?, restoreClipboard?})",
			"doubleClick, move, holdMouse and desktop.elementAt also accept points",
			"target.scroll(point, {dx?, dy?}, options?)",
			"target.drag([[x,y], {x,y}, …], options?)",
			"desktop.clipboard.{read, write, readImage, writeImage}",
		],
	};
	if (topic === undefined) return signatures;
	if (typeof topic !== "string" || !Object.hasOwn(signatures, topic)) throw new ToolError(`help topics: ${Object.keys(signatures).join(", ")}`);
	return signatures[topic];
}

function browserCapabilities(caps) {
	const accessibility = caps.ax === true && !["denied", "unavailable"].includes(caps.axPermission);
	return {
		accessibility,
		tabs: accessibility ? "accessible tab strips only" : "unavailable",
		urlFilter: "only when exposed by tab accessibility attributes",
		javascriptExecution: false, domAccess: false,
	};
}

// Tab roles also occur inside arbitrary pages. Only accept tab groups outside
// document subtrees, never a page's own ARIA controls or an orphaned node.
function browserTabNodes(nodes) {
	const chrome = new Map();
	const tabs = [];
	for (const node of nodes) {
		const parent = chrome.get(node.parentRef);
		if ((!parent && node.depth !== 0) || /^(webarea|document|documentweb|documentframe|textarea)$/i.test(node.role)
			|| /^(AXWebArea|Document|document web|document frame)$/i.test(node.nativeRole)) continue;
		chrome.set(node.ref, node);
		if (parent?.role === "tabgroup" && (node.role === "tab" || node.role === "radio")) tabs.push(node);
	}
	return tabs;
}

async function browserTabs(session, context, options) {
	strictObject(options, ["app", "windowId", "titleContains", "urlContains"], "browser.tabs");
	const { app, windowId, titleContains, urlContains } = options;
	if (windowId !== undefined && !(typeof windowId === "string" && windowId.trim()) && !Number.isSafeInteger(windowId)) {
		throw new ToolError("browser.tabs windowId must be a nonempty string or integer");
	}
	if (typeof app !== "string" || !app.trim() || [titleContains, urlContains].some(s => s !== undefined && (typeof s !== "string" || !s.trim()))) {
		throw new ToolError("browser.tabs requires an exact app name and nonempty strings for any filters");
	}
	const { signal, snapshot } = context;
	const listing = await listWindowSnapshot(session, signal, snapshot.runtimeIdentity);
	const windows = listing.windows.filter(w => w.app.toLowerCase() === app.toLowerCase() && (windowId === undefined || String(windowId) === w.id));
	const issues = [];
	const tabs = [];
	if (!windows.length) issues.push({ code: "no_visible_window", scope: windowScope() });
	if (listing.truncated || windows.length > 8) issues.push({ code: "window_list_incomplete" });
	for (const win of windows.slice(0, 8)) {
		const issue = code => issues.push({ windowId: win.id, code });
		try {
			const tree = await nativeCall(signal, () => session.axSnapshot(win.id, { format: "json", all: true, maxNodes: 2000 }));
			if (tree.truncated || tree.skipped) issue("partial_tree");
			const candidates = browserTabNodes(tree.nodes ?? []);
			if (!candidates.length) issue("no_accessible_tab_strip");
			let missingUrl = false;
			for (const node of candidates) {
				if (titleContains && !node.title?.toLowerCase().includes(titleContains.toLowerCase())) continue;
				if (urlContains) {
					const attrs = Object.fromEntries(await nativeCall(signal, () => session.axAttributes(node.ref)));
					const url = attrs.AXURL || attrs.url || attrs.uri;
					if (typeof url !== "string" || !/^https?:\/\//i.test(url)) { missingUrl = true; continue; }
					if (!url.includes(urlContains)) continue;
				}
				tabs.push({ windowId: win.id, ref: node.ref, title: node.title, enabled: node.enabled, selected: node.selected, value: node.value });
			}
			if (missingUrl) issue("url_unavailable");
		} catch (error) {
			if (error instanceof ToolAbortError || signal.aborted) throw error;
			if (!(error instanceof ToolError)) throw error;
			issue("accessibility_unavailable");
		}
	}
	return { tabs, issues };
}

class El {
	#session;
	#getContext;

	constructor(session, getContext, node) {
		this.#session = session;
		this.#getContext = getContext;
		this.ref = node.ref;
		this.role = node.role;
		this.nativeRole = node.nativeRole;
		this.title = node.title;
		this.description = node.description;
		this.enabled = node.enabled;
		this.focused = node.focused;
		this.childCount = node.childCount;
		this.selected = node.selected;
	}

	async value() {
		const { signal } = this.#getContext();
		return (await nativeCall(signal, () => this.#session.axNode(this.ref))).value;
	}

	async setValue(value) {
		const context = this.#getContext();
		guardRun(context, "setValue");
		await nativeCall(context.signal, () => this.#session.axSetValue(this.ref, value));
	}

	/**
	 * Fills a text control cleanly across both native apps and browser web content.
	 * Uses native AX `setValue()` first; if the target is web content or rejects
	 * `AXValue` writes, falls back to clicking the element, selecting all, and typing.
	 */
	async fill(value, options = {}) {
		const context = this.#getContext();
		guardRun(context, "fill");
		if (typeof value !== "string") throw new ToolError("el.fill(value, options?) requires a string value");
		strictObject(options, ["takeover", "submit", "fallback"], "el.fill options");
		let method = "ax";
		let target = null;
		const useKeyboard = async () => {
			const node = await nativeCall(context.signal, () => this.#session.axNode(this.ref));
			target = node.windowId ?? "desktop";
			const takeover = options.takeover ?? (process.platform === "darwin" ? true : undefined);
			const opts = pointerOptions({ takeover });
			await nativeCall(context.signal, () => this.#session.axClick(this.ref, opts));
			const selectAll = process.platform === "darwin" ? ["Meta", "a"] : ["Ctrl", "a"];
			await nativeCall(context.signal, () => this.#session.keyChord(target, selectAll, opts));
			if (value.length > 0) {
				await nativeCall(context.signal, () => this.#session.typeText(target, value, opts));
			} else {
				await nativeCall(context.signal, () => this.#session.keyChord(target, ["Backspace"], opts));
			}
			context.pendingInput = target;
			method = "keyboard";
		};
		if (options.takeover === true) {
			await useKeyboard();
		} else {
			try {
				await nativeCall(context.signal, () => this.#session.axSetValue(this.ref, value));
			} catch (error) {
				const message = error?.message ?? "";
				const isWebOrUnsettable =
					/web content|incomplete AX ancestry|not settable|terminal AX text/i.test(message);
				if (options.fallback === false || !isWebOrUnsettable) throw error;
				await useKeyboard();
			}
		}
		if (options.submit === true) {
			if (!target) {
				const node = await nativeCall(context.signal, () => this.#session.axNode(this.ref));
				target = node.windowId ?? "desktop";
			}
			const takeover = options.takeover ?? (process.platform === "darwin" ? true : undefined);
			await nativeCall(context.signal, () => this.#session.keyChord(target, ["Enter"], pointerOptions({ takeover })));
			context.pendingInput = target;
		}
		return { method, submitted: options.submit === true };
	}

	async bounds() {
		const { signal } = this.#getContext();
		const node = await nativeCall(signal, () => this.#session.axNode(this.ref));
		if (node.x === undefined || node.y === undefined || node.width === undefined || node.height === undefined) return null;
		return { x: node.x, y: node.y, width: node.width, height: node.height };
	}

	async attributes() {
		const { signal } = this.#getContext();
		return Object.fromEntries(await nativeCall(signal, () => this.#session.axAttributes(this.ref)));
	}

	async actions() {
		const { signal } = this.#getContext();
		return (await nativeCall(signal, () => this.#session.axNode(this.ref))).actions ?? [];
	}

	async perform(action) {
		const context = this.#getContext();
		guardRun(context, "perform");
		await nativeCall(context.signal, () => this.#session.axPerform(this.ref, action));
	}

	async activate(options = {}) {
		const context = this.#getContext();
		guardRun(context, "activate");
		const plan = structuredClone(options);
		strictObject(plan, ["expect", "fallback"], "activate options");
		if (plan.fallback !== undefined && (plan.fallback !== "click" || !plan.expect)) throw new ToolError("activate fallback must be 'click' with an observable expect condition");
		if (!Object.hasOwn(plan, "expect")) {
			const node = await nativeCall(context.signal, () => this.#session.axNode(this.ref));
			if (node.nativeRole?.startsWith("AX") && node.actions?.length && !node.actions.includes("AXPress")) {
				await nativeCall(context.signal, () => this.#session.axClick(this.ref, pointerOptions()));
				if (node.windowId) context.pendingInput = node.windowId;
				return { outcome: "dispatched", method: "click", inputSent: true };
			}
			await this.press();
			return { outcome: "dispatched", method: "press", inputSent: true };
		}
		const { expect } = plan;
		strictObject(expect, ["windowTitleContains", "elementQuery", "elementValueEquals", "elementFocused", "selected", "timeoutMs"], "activate expectation");
		if (expect.elementQuery !== undefined) validateElementQuery(expect.elementQuery);
		if (expect.windowTitleContains !== undefined && (typeof expect.windowTitleContains !== "string" || !expect.windowTitleContains.trim())) {
			throw new ToolError("windowTitleContains requires a non-empty title");
		}
		if (expect.elementValueEquals !== undefined && typeof expect.elementValueEquals !== "string") throw new ToolError("elementValueEquals requires a string");
		if (expect.selected !== undefined && typeof expect.selected !== "boolean") throw new ToolError("selected requires a boolean");
		if (expect.elementFocused !== undefined && typeof expect.elementFocused !== "boolean") throw new ToolError("elementFocused requires a boolean");
		if (expect.timeoutMs !== undefined && (!Number.isInteger(expect.timeoutMs) || expect.timeoutMs < 50 || expect.timeoutMs > 60000)) {
			throw new ToolError("timeoutMs must be an integer from 50 to 60000");
		}
		if (!Object.entries(expect).some(([key, value]) => key !== "timeoutMs" && value !== undefined)) throw new ToolError("activate requires an observable expectation");
		const elementRef = this.ref;
		const node = await nativeCall(context.signal, () => this.#session.axNode(elementRef));
		if (!node.windowId) throw new ToolError("Verified activation needs an element from a window's ax() or find(). Nothing was sent.");
		if (expect.selected !== undefined && !expect.elementQuery && typeof node.selected !== "boolean") {
			throw new ToolError("This control does not expose selected state. Inspect value() or use a window title or elementQuery expectation. Nothing was sent.");
		}
		const req = { target: node.windowId, elementRef, expect };
		if (node.nativeRole?.startsWith("AX") && node.actions?.length && !node.actions.includes("AXPress")) {
			if (plan.fallback !== "click") throw new ToolError("AXPress unavailable. AXShowMenu is not activation. Inspect the target and explicitly opt into fallback:'click' with expect only for a visible control. Nothing was sent.");
			return await nativeCall(context.signal, () => this.#session.verifiedActivationClick(req));
		}
		return await nativeCall(context.signal, () => this.#session.verifiedPress(req));
	}

	async press() {
		const context = this.#getContext();
		guardRun(context, "press");
		await nativeCall(context.signal, () => this.#session.axPerform(this.ref, "press"));
	}

	async click(options) {
		const context = this.#getContext();
		guardRun(context, "click");
		await nativeCall(context.signal, () => this.#session.axClick(this.ref, pointerOptions(options)));
	}

	async focus() {
		const context = this.#getContext();
		guardRun(context, "focus");
		await nativeCall(context.signal, () => this.#session.axFocus(this.ref));
	}

	/**
	 * Scrolls this element into view using native AX (`AXScrollToVisible` /
	 * `ScrollIntoView`) when available, falling back to incremental window
	 * scrolling toward the element's bounds.
	 */
	async scrollIntoView(options = {}) {
		const context = this.#getContext();
		guardRun(context, "scrollIntoView");
		strictObject(options, ["maxSteps", "takeover"], "el.scrollIntoView options");
		const node = await nativeCall(context.signal, () => this.#session.axNode(this.ref));
		const actions = node.actions ?? [];
		const nativeAction = actions.find(a => a === "AXScrollToVisible" || /^scrollintoview$/i.test(a));
		if (nativeAction) {
			await nativeCall(context.signal, () => this.#session.axPerform(this.ref, nativeAction));
			const bounds = await this.bounds();
			return { scrolled: true, method: "ax", bounds };
		}
		if (!node.windowId) {
			return { scrolled: false, method: "none", bounds: await this.bounds() };
		}
		const win = await nativeCall(context.signal, () => this.#session.getWindow(node.windowId));
		const maxSteps = Number.isInteger(options.maxSteps) ? Math.max(1, Math.min(options.maxSteps, 20)) : 8;
		const isVisible = b =>
			b &&
			b.x + b.width > win.x &&
			b.x < win.x + win.width &&
			b.y + b.height > win.y &&
			b.y < win.y + win.height;
		let bounds = await this.bounds();
		if (isVisible(bounds)) return { scrolled: false, method: "already_visible", bounds };
		if (!bounds) return { scrolled: false, method: "none", bounds: null };
		// Establish a coordinate frame for scrolling inside the window.
		const frame = await nativeCall(context.signal, () =>
			this.#session.capture(node.windowId, captureCaps(context, { preview: true })),
		);
		const cx = Math.round(frame.coordinateWidth / 2);
		const cy = Math.round(frame.coordinateHeight / 2);
		const opts = pointerOptions({ takeover: options.takeover });
		for (let i = 0; i < maxSteps; i++) {
			const dy = bounds.y < win.y ? -240 : bounds.y + bounds.height > win.y + win.height ? 240 : 0;
			const dx = bounds.x < win.x ? -240 : bounds.x + bounds.width > win.x + win.width ? 240 : 0;
			if (dx === 0 && dy === 0) break;
			await nativeCall(context.signal, () => this.#session.scroll(node.windowId, cx, cy, dx, dy, opts));
			context.pendingInput = node.windowId;
			await sleep(80, context.signal);
			bounds = await this.bounds();
			if (isVisible(bounds)) return { scrolled: true, method: "scroll", bounds };
			if (!bounds) break;
		}
		return { scrolled: true, method: "scroll", bounds };
	}

	async parent() {
		const { signal } = this.#getContext();
		const node = await nativeCall(signal, () => this.#session.axParent(this.ref));
		return node ? new El(this.#session, this.#getContext, node) : null;
	}

	async children() {
		const { signal } = this.#getContext();
		return elementList(
			(await nativeCall(signal, () => this.#session.axChildren(this.ref))).map(node => new El(this.#session, this.#getContext, node)),
		);
	}
}

const ELEMENT_METHODS = Object.getOwnPropertyNames(El.prototype).filter(name => name !== "constructor");

/** Returns a promise for an `El` that also proxies every `El` method for chaining without `await`. */
function refPromise(session, getContext, ref) {
	const promise = markHandled((async () => {
		const { signal } = getContext();
		return new El(session, getContext, await nativeCall(signal, () => session.axNode(ref)));
	})());
	for (const method of ELEMENT_METHODS) {
		promise[method] = (...args) => promise.then(el => el[method](...args));
	}
	return promise;
}

/** Element arrays from `find()`/`children()` reject element helpers with the fix instead of "x.click is not a function". */
function elementList(elements) {
	for (const method of ELEMENT_METHODS) {
		Object.defineProperty(elements, method, {
			enumerable: false,
			value() {
				throw new ToolError(
					`\`${method}()\` was called on a list of ${elements.length} element(s), not on an element. find() and children() return arrays; select one first, e.g. \`const [el] = await win.find({ role: "textfield" }); await el.${method}(…)\`. Nothing was sent.`,
				);
			},
		});
	}
	return elements;
}

// These are hints from untrusted accessibility content, never a trigger for
// recovery input. Do not treat a Reload toolbar button or a tab title as a crash.
function axPageState(nodes) {
	const evidence = new Set();
	let status = "unknown";
	for (const node of nodes) {
		if (!/^(heading|statictext|text|document|webarea|alert|paragraph|label)$/i.test(node.role)) continue;
		for (const field of [node.title, node.description, node.value]) {
			if (typeof field !== "string") continue;
			const text = field.trim().replaceAll("’", "'");
			if (/^(aw, snap!|gah[.!]? your tab just crashed[.!]?|this (?:tab|page) has crashed[.!]?|sad tab|error code: (?:status_access_violation|result_code_hung|sigsegv|out of memory))$/i.test(text)) {
				status = "crashed";
			} else if (/^(this site can't be reached|this page (?:isn't working|can't be displayed)|problem loading page|server not found|(?:dns_probe|err)_[A-Z_]+)$/i.test(text)) {
				if (status === "unknown") status = "error";
			} else continue;
			if (evidence.size < 4) evidence.add(text.slice(0, 120));
		}
	}
	return { status, evidence: [...evidence] };
}

function validateElementQuery(query) {
	strictObject(query, ["role", "title", "value"], "elementQuery");
	const filters = Object.values(query);
	if (!filters.length || filters.some(value => typeof value !== "string" || !value.trim())) {
		throw new ToolError("elementQuery requires non-empty element filters");
	}
}

function validateSequence(steps) {
	if (!Array.isArray(steps) || steps.length < 1 || steps.length > 4) {
		throw new ToolError("act.sequence requires 1–4 steps");
	}
	// Snapshot the plan before awaiting. Refs can point outside this window;
	// a caller-supplied query limit could hide duplicate matches.
	const plan = structuredClone(steps);
	for (const step of plan) {
		const fill = step?.action === "fill";
		strictObject(step, ["action", "elementQuery", fill ? "value" : "expect"], "sequence step");
		validateElementQuery(step.elementQuery);
		if (fill) {
			if (typeof step.value !== "string") throw new ToolError("sequence fill requires a string value");
		} else {
			if (step.action !== "press") throw new ToolError("sequence supports only fill and press");
			strictObject(step.expect, ["elementQuery", "elementValueEquals"], "sequence press expectation");
			validateElementQuery(step.expect.elementQuery);
			if (step.expect.elementValueEquals !== undefined && typeof step.expect.elementValueEquals !== "string") {
				throw new ToolError("sequence elementValueEquals must be a string");
			}
		}
	}
	return plan;
}

class Win {
	#session;
	#getContext;
	#snapshot;

	constructor(session, getContext, window) {
		this.#session = session;
		this.#getContext = getContext;
		this.#snapshot = window;
		this.id = window.id;
		this.app = window.app;
		this.title = window.title;
		this.pid = window.pid;
		this.bounds = { x: window.x, y: window.y, width: window.width, height: window.height };
		this.focused = window.focused;
	}

	screenshot(options) {
		if (options?.annotate === true) {
			return this.observe(options);
		}
		return captureScreenshot(this.#session, this.#getContext, this.id, options, undefined, this);
	}

	zoom(region, options) {
		if (!region || typeof region !== "object" || Array.isArray(region)) {
			throw new ToolError("zoom requires a region { x, y, width, height } in the last full screenshot's pixels");
		}
		return captureScreenshot(this.#session, this.#getContext, this.id, options, region, this);
	}

	locate(description) {
		return locateTarget(this.#session, this.#getContext, this.id, description);
	}

	async click(x, y, options) {
		const context = this.#getContext();
		guardRun(context, "click");
		[x, y, options] = pointerArgs("click", this.id, x, y, options);
		await nativeCall(context.signal, () => this.#session.click(this.id, x, y, pointerOptions(options)));
		context.pendingInput = this.id;
	}

	async doubleClick(x, y, options) {
		const context = this.#getContext();
		guardRun(context, "doubleClick");
		[x, y, options] = pointerArgs("doubleClick", this.id, x, y, options);
		await nativeCall(context.signal, () => this.#session.click(this.id, x, y, pointerOptions({ ...options, count: 2 })));
		context.pendingInput = this.id;
	}

	async move(x, y) {
		const context = this.#getContext();
		guardRun(context, "move");
		[x, y] = pointerArgs("move", this.id, x, y);
		await nativeCall(context.signal, () => this.#session.moveMouse(this.id, x, y, pointerOptions()));
	}

	async drag(points, options) {
		const context = this.#getContext();
		guardRun(context, "drag");
		if (!Array.isArray(points) || points.length < 2) throw new ToolError("drag requires an array of at least two points");
		await nativeCall(context.signal, () =>
			this.#session.drag(
				this.id,
				points.map(point => {
					if (Array.isArray(point) && (point.length !== 2 || !point.every(Number.isFinite))) {
						throw new ToolError("drag tuples must be [x,y] pairs of two finite numbers");
					}
					const [x, y] = Array.isArray(point)
						? pointerArgs("drag", this.id, point[0], point[1])
						: pointerArgs("drag", this.id, point);
					return { x, y };
				}),
				pointerOptions(options),
			),
		);
		context.pendingInput = this.id;
	}

	async scroll(x, y, options) {
		const context = this.#getContext();
		guardRun(context, "scroll");
		[x, y, options = {}] = pointerArgs("scroll", this.id, x, y, options);
		await nativeCall(context.signal, () =>
			this.#session.scroll(this.id, x, y, options.dx ?? 0, options.dy ?? 0, pointerOptions(options)),
		);
	}

	async type(text, options) {
		const context = this.#getContext();
		guardRun(context, "type");
		await guardKeyboard(this.#session, context, this.id, this.pid);
		await nativeCall(context.signal, () => this.#session.typeText(this.id, text, pointerOptions(options)));
		context.pendingInput = this.id;
	}

	async press(chord, options) {
		const context = this.#getContext();
		guardRun(context, "press");
		if (typeof chord === "string" && /^e\d+$/.test(chord.trim())) {
			throw new ToolError(
				`press(${JSON.stringify(chord)}) on a window sends a keyboard chord, not an accessibility ref. To press element ${chord}, use \`await win.ref(${JSON.stringify(chord)}).press()\`.`,
			);
		}
		await guardKeyboard(this.#session, context, this.id, this.pid);
		await nativeCall(context.signal, () => this.#session.keyChord(this.id, chordKeys(chord), pointerOptions(options)));
		context.pendingInput = this.id;
	}

	async holdKeys(keys, options) {
		const context = this.#getContext();
		guardRun(context, "holdKeys");
		validateHold(options);
		validateKeys(keys, "keys");
		await guardKeyboard(this.#session, context, this.id, this.pid);
		await nativeCall(context.signal, () => this.#session.holdKeys(this.id, keys, options));
		context.pendingInput = this.id;
	}

	async holdMouse(x, y, options) {
		const context = this.#getContext();
		guardRun(context, "holdMouse");
		[x, y, options] = pointerArgs("holdMouse", this.id, x, y, options);
		validateHold(options);
		if (options.keys !== undefined) validateKeys(options.keys, "keys");
		await nativeCall(context.signal, () => this.#session.holdMouse(this.id, x, y, options));
		context.pendingInput = this.id;
	}

	async mouseDown(x, y, options) {
		const context = this.#getContext();
		guardRun(context, "mouseDown");
		[x, y, options] = pointerArgs("mouseDown", this.id, x, y, options);
		await nativeCall(context.signal, () => this.#session.mouseDown(this.id, x, y, pointerOptions(options)));
		context.pendingInput = this.id;
	}

	async mouseUp(x, y, options) {
		const context = this.#getContext();
		guardRun(context, "mouseUp");
		[x, y, options] = pointerArgs("mouseUp", this.id, x, y, options);
		await nativeCall(context.signal, () => this.#session.mouseUp(this.id, x, y, pointerOptions(options)));
		context.pendingInput = this.id;
	}

	async keyDown(key, options) {
		const context = this.#getContext();
		guardRun(context, "keyDown");
		if (typeof key !== "string" || !key.trim()) throw new ToolError("keyDown requires a non-empty key name");
		await guardKeyboard(this.#session, context, this.id, this.pid);
		await nativeCall(context.signal, () => this.#session.keyDown(this.id, key, pointerOptions(options)));
		context.pendingInput = this.id;
	}

	async keyUp(key, options) {
		const context = this.#getContext();
		guardRun(context, "keyUp");
		if (typeof key !== "string" || !key.trim()) throw new ToolError("keyUp requires a non-empty key name");
		await guardKeyboard(this.#session, context, this.id, this.pid);
		await nativeCall(context.signal, () => this.#session.keyUp(this.id, key, pointerOptions(options)));
		context.pendingInput = this.id;
	}

	/**
	 * Pastes `text` via the system clipboard (`Cmd+V` on macOS, `Ctrl+V` on
	 * Windows/Linux) and restores the previous clipboard text afterwards.
	 * Ideal for long text, code blocks, multiline strings, or emoji/Unicode.
	 */
	async paste(text, options = {}) {
		const context = this.#getContext();
		guardRun(context, "paste");
		if (typeof text !== "string") throw new ToolError("paste(text, options?) requires a string");
		strictObject(options, ["takeover", "restoreClipboard", "settleMs"], "paste options");
		const restore = options.restoreClipboard !== false;
		const settleMs = Number.isFinite(options.settleMs) ? Math.max(0, Math.min(options.settleMs, 2000)) : 80;
		await guardKeyboard(this.#session, context, this.id, this.pid);
		let previous = null;
		let hadPrevious = false;
		if (restore) {
			try {
				previous = await nativeCall(context.signal, () => native("clipboardRead"));
				hadPrevious = typeof previous === "string";
			} catch {
				hadPrevious = false;
			}
		}
		try {
			await nativeCall(context.signal, () => native("clipboardWrite", { text }));
			const chord = process.platform === "darwin" ? ["Meta", "v"] : ["Ctrl", "v"];
			await nativeCall(context.signal, () =>
				this.#session.keyChord(this.id, chord, pointerOptions({ takeover: options.takeover })),
			);
			context.pendingInput = this.id;
			if (restore && settleMs > 0) await sleep(settleMs, context.signal);
		} finally {
			if (restore && hadPrevious) {
				try {
					await native("clipboardWrite", { text: previous });
				} catch {
					// Best-effort restoration.
				}
			}
		}
	}

	/** Runs native on-device OCR on this target and returns text + clickable line bounds. */
	async ocr(options = {}) {
		const context = this.#getContext();
		strictObject(options, ["preview", "maxWidth", "maxHeight"], "ocr options");
		return await nativeCall(context.signal, () => this.#session.ocr(this.id, captureCaps(context, options)));
	}

	/** Finds OCR text lines matching a string or RegExp, returning clickable `{text, x, y, width, height, cx, cy}` entries. */
	async findText(query, options = {}) {
		if (typeof query !== "string" && !(query instanceof RegExp)) {
			throw new ToolError("findText(query, options?) requires a string or RegExp");
		}
		strictObject(options, ["caseSensitive", "preview", "maxWidth", "maxHeight"], "findText options");
		const { caseSensitive, ...ocrOpts } = options;
		const res = await this.ocr(ocrOpts);
		const needle = typeof query === "string" && !caseSensitive ? query.toLowerCase() : query;
		return (res.lines ?? []).filter(line => {
			if (needle instanceof RegExp) return needle.test(line.text);
			return caseSensitive ? line.text.includes(needle) : line.text.toLowerCase().includes(needle);
		});
	}

	/**
	 * Portable file-dialog navigation: opens the path entry bar (`Cmd+Shift+G`
	 * on macOS, `Ctrl+L` on Linux, `Alt+N` on Windows), pastes `filePath`, and
	 * presses Enter (and a second Enter when `confirm: true`).
	 */
	async selectPath(filePath, options = {}) {
		const context = this.#getContext();
		guardRun(context, "selectPath");
		if (typeof filePath !== "string" || !filePath.trim() || filePath.includes("\0")) {
			throw new ToolError("selectPath(filePath, options?) requires a non-empty path without NUL");
		}
		strictObject(options, ["confirm", "takeover", "settleMs"], "selectPath options");
		const settleMs = Number.isFinite(options.settleMs) ? Math.max(50, Math.min(options.settleMs, 2000)) : 200;
		const takeover = options.takeover ?? true;
		const opts = pointerOptions({ takeover });
		await guardKeyboard(this.#session, context, this.id, this.pid);
		if (process.platform === "darwin") {
			await nativeCall(context.signal, () => this.#session.keyChord(this.id, ["Meta", "Shift", "g"], opts));
			await sleep(settleMs, context.signal);
			await this.paste(filePath, { takeover });
			await sleep(80, context.signal);
			await nativeCall(context.signal, () => this.#session.keyChord(this.id, ["Enter"], opts));
		} else if (process.platform === "win32") {
			await nativeCall(context.signal, () => this.#session.keyChord(this.id, ["Alt", "n"], opts));
			await sleep(settleMs, context.signal);
			await this.paste(filePath, { takeover });
			await sleep(80, context.signal);
			await nativeCall(context.signal, () => this.#session.keyChord(this.id, ["Enter"], opts));
		} else {
			await nativeCall(context.signal, () => this.#session.keyChord(this.id, ["Ctrl", "l"], opts));
			await sleep(settleMs, context.signal);
			await this.paste(filePath, { takeover });
			await sleep(80, context.signal);
			await nativeCall(context.signal, () => this.#session.keyChord(this.id, ["Enter"], opts));
		}
		if (options.confirm === true) {
			await sleep(settleMs, context.signal);
			await nativeCall(context.signal, () => this.#session.keyChord(this.id, ["Enter"], opts));
		}
		context.pendingInput = this.id;
		return { path: filePath, confirmed: options.confirm === true };
	}

	async observe(options) {
		const context = this.#getContext();
		if (options?.preferAx !== undefined) {
			// A second hit proves ambiguity. Never pick the first or click through it.
			const query = structuredClone(options.preferAx);
			validateElementQuery(query);
			const matches = await this.find({ ...query, limit: 2 });
			if (matches.length) return { target: this.id, matches: [...matches], ambiguous: matches.length > 1 };
			return this.screenshot({ preview: true, silent: options.silent });
		}
		const result = await nativeCall(context.signal, () =>
			this.#session.observe(
				this.id,
				captureCaps(context, options),
				options && { all: options.all, maxDepth: options.maxDepth, annotate: options.annotate },
			),
		);
		const screenshot = await emitScreenshot(context, result.capture, options, this);
		if (!options?.silent) context.output.push({ type: "text", text: result.accessibility.text });
		return {
			...screenshot,
			ax: result.accessibility.text,
			nodeCount: result.accessibility.nodeCount,
			truncated: result.accessibility.truncated,
			...(result.accessibility.visualRegions ? { visualRegions: result.accessibility.visualRegions } : {}),
		};
	}

	get menu() {
		return {
			items: async path => {
				const context = this.#getContext();
				const segments = path === undefined ? undefined : typeof path === "string" ? [path] : path;
				if (segments !== undefined) validateKeys(segments, "menu path", { allowEmpty: true });
				return await nativeCall(context.signal, () => this.#session.menuItems(this.id, segments));
			},
			select: async (path, options) => {
				const context = this.#getContext();
				guardRun(context, "menu.select");
				validateKeys(path, "menu path");
				await nativeCall(context.signal, () => this.#session.menuSelect(this.id, path, options));
			},
		};
	}

	async #sequence(steps, background = false) {
		const context = this.#getContext();
		guardRun(context, "act.sequence");
		const plan = validateSequence(steps);
		const target = this.#snapshot;
		const results = [];
		for (const { action, ...options } of plan) {
			const stop = reason => [...results, { action, reason, outcome: "not_applied", inputSent: false }];
			if ((!background && !target.focused) || !Number.isInteger(target.pid) || target.pid <= 0) {
				return stop("Expected a known process ID and, for interactive sequences, a focused window");
			}
			const live = await nativeCall(context.signal, () => this.#session.getWindow(target.id));
			if (!live || ["focused", "id", "app", "pid", "title", "x", "y", "width", "height"].some(key => live[key] !== target[key])) {
				return stop("Window identity, focus or bounds changed");
			}
			if (!background) {
				const control = await nativeCall(context.signal, () => this.#session.controlState());
				if (control?.active !== true) return stop("Active task control required");
			}
			const win = new Win(this.#session, this.#getContext, live);
			const precondition = {
				windowId: target.id, expectedPid: target.pid, requireFocused: target.focused,
				expectedBounds: { ...win.bounds, tolerancePx: 0 },
				expectedAppContains: target.app, expectedTitleContains: target.title, requireElementEnabled: true,
			};
			// Only validated AX queries reach this point. No key/menu or coordinate fallback.
			const result = await win.act[action]({ ...options, precondition, takeover: false });
			results.push(result);
			if (result.outcome !== "verified") break;
		}
		return results;
	}

	get act() {
		return {
			sequence: steps => this.#sequence(steps),
			background: steps => this.#sequence(steps, true),
			press: async options => {
				const context = this.#getContext();
				guardRun(context, "act.press");
				if (!options || typeof options !== "object" || Array.isArray(options)) {
					throw new ToolError("act.press requires an options object");
				}
				return await nativeCall(context.signal, () => this.#session.verifiedPress({ ...options, target: this.id }));
			},
			fill: async options => {
				const context = this.#getContext();
				guardRun(context, "act.fill");
				if (!options || typeof options !== "object" || Array.isArray(options)) {
					throw new ToolError("act.fill requires an options object");
				}
				return await nativeCall(context.signal, () => this.#session.verifiedFill({ ...options, target: this.id }));
			},
			saveExport: async options => {
				const context = this.#getContext();
				guardRun(context, "act.saveExport");
				if (!options || typeof options !== "object" || Array.isArray(options)) {
					throw new ToolError("act.saveExport requires an options object");
				}
				return await nativeCall(context.signal, () => this.#session.verifiedSaveExport({ ...options, target: this.id }));
			},
		};
	}

	/** Visible sibling windows, sheets, or modal dialogs owned by the same process, focused first. */
	async dialogs() {
		if (!Number.isInteger(this.pid) || this.pid <= 0) return [];
		const { signal, snapshot } = this.#getContext();
		const listing = await listWindowSnapshot(this.#session, signal, snapshot.runtimeIdentity);
		return listing.windows
			.filter(window => window.pid === this.pid && window.id !== this.id)
			.sort((a, b) => Number(b.focused) - Number(a.focused))
			.map(window => Object.assign(new Win(this.#session, this.#getContext, window), window));
	}

	/**
	 * Runs a cohesive sequence of window steps (click, doubleClick, type, press,
	 * scroll, wait, fill) with shared `takeover` and optional early stop if a
	 * modal dialog or sheet opens on the same process.
	 *
	 * Contiguous native input steps (`click`, `doubleClick`, `type`, `press`,
	 * `scroll`, `wait`) are dispatched in a single native `batch` call so
	 * foreground focus is acquired and restored once without per-step flicker.
	 */
	async batch(steps, options = {}) {
		const context = this.#getContext();
		guardRun(context, "batch");
		if (!Array.isArray(steps) || steps.length < 1 || steps.length > 32) {
			throw new ToolError("win.batch(steps, options?) requires 1–32 steps");
		}
		strictObject(options, ["takeover", "stopOnDialog"], "win.batch options");
		const stopOnDialog = options.stopOnDialog !== false;
		const canNative = typeof this.#session.batch === "function";
		const toNativeStep = step => {
			switch (step.action) {
				case "click": {
					const [x, y] = pointerArgs("click", this.id, step.x, step.y);
					return { action: "click", x, y, button: step.button, count: step.count, modifiers: step.modifiers };
				}
				case "doubleClick": {
					const [x, y] = pointerArgs("doubleClick", this.id, step.x, step.y);
					return { action: "doubleClick", x, y, button: step.button, modifiers: step.modifiers };
				}
				case "type":
					return { action: "type", text: String(step.text ?? "") };
				case "press":
					return { action: "press", keys: chordKeys(step.chord ?? step.keys) };
				case "scroll": {
					const [x, y] = pointerArgs("scroll", this.id, step.x, step.y);
					return { action: "scroll", x, y, dx: step.dx ?? 0, dy: step.dy ?? 0 };
				}
				case "wait":
					return { action: "wait", ms: Math.max(0, Math.round(step.ms ?? 100)) };
				default:
					return null;
			}
		};
		const priorDialogs = stopOnDialog ? new Set((await this.dialogs()).map(d => d.id)) : new Set();
		let completed = 0;
		let index = 0;
		while (index < steps.length) {
			const step = steps[index];
			if (!step || typeof step !== "object" || Array.isArray(step)) {
				throw new ToolError("each batch step must be an object with an `action` field");
			}
			// Coalesce contiguous native-eligible steps sharing the same takeover mode.
			if (canNative && step.action !== "fill") {
				const runTakeover = step.takeover ?? options.takeover;
				const nativeSteps = [];
				let hasKeyboard = false;
				let end = index;
				while (end < steps.length) {
					const candidate = steps[end];
					if (!candidate || typeof candidate !== "object" || Array.isArray(candidate)) {
						throw new ToolError("each batch step must be an object with an `action` field");
					}
					if (candidate.action === "fill") break;
					const candidateTakeover = candidate.takeover ?? options.takeover;
					if (candidateTakeover !== runTakeover) break;
					const mapped = toNativeStep(candidate);
					if (!mapped) throw new ToolError(`unsupported batch action: ${String(candidate.action)}`);
					if (candidate.action === "type" || candidate.action === "press") hasKeyboard = true;
					nativeSteps.push(mapped);
					end += 1;
				}
				if (hasKeyboard) await guardKeyboard(this.#session, context, this.id, this.pid);
				const result = await nativeCall(context.signal, () =>
					this.#session.batch(this.id, nativeSteps, {
						...(runTakeover !== undefined ? { takeover: runTakeover } : {}),
						stopOnDialog,
					}),
				);
				completed += result.completed;
				context.pendingInput = this.id;
				if (result.stoppedForDialog) {
					const dialogs = (result.dialogs ?? []).map(w => Object.assign(new Win(this.#session, this.#getContext, w), w));
					return { completed, total: steps.length, stoppedForDialog: true, dialogs };
				}
				index = end;
				continue;
			}
			const takeover = step.takeover ?? options.takeover;
			const opts = takeover === undefined ? undefined : { takeover };
			switch (step.action) {
				case "click":
					await this.click(step.x, step.y, { ...opts, button: step.button, count: step.count, modifiers: step.modifiers });
					break;
				case "doubleClick":
					await this.doubleClick(step.x, step.y, { ...opts, button: step.button, modifiers: step.modifiers });
					break;
				case "type":
					await this.type(step.text, opts);
					break;
				case "press":
					await this.press(step.chord ?? step.keys, opts);
					break;
				case "scroll":
					await this.scroll(step.x, step.y, { dx: step.dx ?? 0, dy: step.dy ?? 0, ...opts });
					break;
				case "fill": {
					const el = await this.ref(step.ref);
					await el.fill(step.value, { takeover, submit: step.submit });
					break;
				}
				case "wait":
					await sleep(step.ms ?? 100, context.signal);
					break;
				default:
					throw new ToolError(`unsupported batch action: ${String(step.action)}`);
			}
			completed += 1;
			index += 1;
			if (stopOnDialog && step.action !== "wait") {
				const currentDialogs = await this.dialogs();
				const opened = currentDialogs.filter(d => !priorDialogs.has(d.id));
				if (opened.length > 0) {
					return { completed, total: steps.length, stoppedForDialog: true, dialogs: opened };
				}
			}
		}
		return { completed, total: steps.length, stoppedForDialog: false, dialogs: [] };
	}

	/**
	 * Change-aware polling helper replacing brittle fixed `sleep()` calls.
	 * Supports `{ ax, axGone, text, changed, settled, dialog }`.
	 */
	async waitUntil(condition, options = {}) {
		const context = this.#getContext();
		if (!condition || typeof condition !== "object" || Array.isArray(condition)) {
			throw new ToolError("win.waitUntil(condition, options?) requires a condition object");
		}
		strictObject(condition, ["ax", "axGone", "text", "changed", "settled", "dialog"], "win.waitUntil condition");
		strictObject(options, ["timeoutMs", "pollMs", "minChangeRatio", "settleMs", "throwOnTimeout"], "win.waitUntil options");
		const timeoutMs = Number.isFinite(options.timeoutMs) ? Math.max(0, options.timeoutMs) : 5000;
		const pollMs = Number.isFinite(options.pollMs) ? Math.max(25, options.pollMs) : 150;
		const minChangeRatio = Number.isFinite(options.minChangeRatio) ? options.minChangeRatio : 0.002;
		const settleMs = Number.isFinite(options.settleMs) ? Math.max(50, options.settleMs) : 350;
		const throwOnTimeout = options.throwOnTimeout !== false;
		const started = Date.now();
		const deadline = started + timeoutMs;
		const priorDialogs = condition.dialog ? new Set((await this.dialogs()).map(d => d.id)) : null;
		const caps = captureCaps(context, { preview: true });
		if (condition.changed || condition.settled) {
			// Establish baseline frame without PNG encoding.
			await nativeCall(context.signal, () => this.#session.captureDiff(this.id, caps));
		}
		let settledSince = null;
		while (true) {
			throwIfAborted(context.signal);
			if (condition.ax !== undefined) {
				const matches = await this.find(condition.ax);
				if (matches.length > 0) {
					return { matched: true, elapsedMs: Date.now() - started, matches };
				}
			} else if (condition.axGone !== undefined) {
				const matches = await this.find(condition.axGone);
				if (matches.length === 0) {
					return { matched: true, elapsedMs: Date.now() - started };
				}
			} else if (condition.text !== undefined) {
				const snapshot = await this.ax();
				const hit = condition.text instanceof RegExp
					? condition.text.test(snapshot)
					: snapshot.includes(String(condition.text));
				if (hit) {
					return { matched: true, elapsedMs: Date.now() - started };
				}
			} else if (condition.dialog) {
				const opened = (await this.dialogs()).filter(d => !priorDialogs.has(d.id));
				if (opened.length > 0) {
					return { matched: true, elapsedMs: Date.now() - started, dialogs: opened };
				}
			} else if (condition.changed) {
				const diff = await nativeCall(context.signal, () => this.#session.captureDiff(this.id, caps));
				if (diff.changed && diff.changeRatio >= minChangeRatio) {
					return { matched: true, elapsedMs: Date.now() - started, diff };
				}
			} else if (condition.settled) {
				const diff = await nativeCall(context.signal, () => this.#session.captureDiff(this.id, caps));
				if (!diff.changed || diff.changeRatio < minChangeRatio) {
					if (settledSince === null) settledSince = Date.now();
					if (Date.now() - settledSince >= settleMs) {
						return { matched: true, elapsedMs: Date.now() - started, diff };
					}
				} else {
					settledSince = null;
				}
			} else {
				throw new ToolError("win.waitUntil requires one of: ax, axGone, text, changed, settled, or dialog");
			}
			const remaining = deadline - Date.now();
			if (remaining <= 0) {
				if (!throwOnTimeout) return { matched: false, elapsedMs: Date.now() - started };
				throw new ToolError(`win.waitUntil timed out after ${timeoutMs}ms waiting for ${JSON.stringify(condition)}`);
			}
			await sleep(Math.min(pollMs, remaining), context.signal);
		}
	}

	async bringToCurrentSpace() {
		const context = this.#getContext();
		guardRun(context, "bringToCurrentSpace");
		await nativeCall(context.signal, () => this.#session.bringToCurrentSpace(this.id));
	}

	async raise() {
		const context = this.#getContext();
		guardRun(context, "raise");
		await nativeCall(context.signal, () => this.#session.raiseWindow(this.id));
	}

	async setBounds(bounds) {
		const context = this.#getContext();
		guardRun(context, "setBounds");
		if (!bounds || typeof bounds !== "object" || Array.isArray(bounds)) {
			throw new ToolError("win.setBounds({x?, y?, width?, height?}) requires an object");
		}
		strictObject(bounds, ["x", "y", "width", "height"], "win.setBounds");
		const updated = await nativeCall(context.signal, () => this.#session.setWindowBounds(this.id, bounds));
		Object.assign(this, updated);
		return updated;
	}

	async moveTo(x, y) {
		if (!Number.isFinite(x) || !Number.isFinite(y)) throw new ToolError("win.moveTo(x, y) requires finite numbers");
		return await this.setBounds({ x: Math.round(x), y: Math.round(y) });
	}

	async resize(width, height) {
		if (!Number.isFinite(width) || !Number.isFinite(height) || width < 1 || height < 1) {
			throw new ToolError("win.resize(width, height) requires positive numbers");
		}
		return await this.setBounds({ width: Math.round(width), height: Math.round(height) });
	}

	async minimize() {
		const context = this.#getContext();
		guardRun(context, "minimize");
		await nativeCall(context.signal, () => this.#session.windowAction(this.id, "minimize"));
	}

	async maximize() {
		const context = this.#getContext();
		guardRun(context, "maximize");
		await nativeCall(context.signal, () => this.#session.windowAction(this.id, "maximize"));
	}

	async restore() {
		const context = this.#getContext();
		guardRun(context, "restore");
		await nativeCall(context.signal, () => this.#session.windowAction(this.id, "restore"));
	}

	async close() {
		const context = this.#getContext();
		guardRun(context, "close");
		await nativeCall(context.signal, () => this.#session.windowAction(this.id, "close"));
	}

	async ax(options) {
		const { signal } = this.#getContext();
		const format = options?.format ?? "text";
		if (!["text", "json"].includes(format)) throw new ToolError("ax format must be text or json");
		const snapshot = await nativeCall(signal, () => this.#session.axSnapshot(this.id, options));
		if (format === "text") return snapshot.text;
		return { ...snapshot, pageState: axPageState(snapshot.nodes) };
	}

	async axQuery(query = {}) {
		strictObject(query, ["role", "title", "value", "limit"], "axQuery");
		const { signal } = this.#getContext();
		return await nativeCall(signal, () => this.#session.axQuery(this.id, query));
	}

	async find(query) {
		const { signal } = this.#getContext();
		return elementList(
			(await nativeCall(signal, () => this.#session.axQuery(this.id, query))).map(node => new El(this.#session, this.#getContext, node)),
		);
	}

	/** The first element matching `query`; throws naming the query when nothing matches. */
	async findOne(query) {
		const [first] = await this.find({ ...query, limit: 1 });
		if (!first) {
			throw new ToolError(
				`findOne(${JSON.stringify(query ?? {})}) matched no element; inspect win.ax() for the actual roles and titles. Nothing was sent.`,
			);
		}
		return first;
	}

	ref(ref) {
		return refPromise(this.#session, this.#getContext, ref);
	}
}

// A getter keeps this fallback out of both enumerable keys and the callable-method hint below.
function withCaptureAlias(target) {
	return Object.defineProperty(target, "capture", { get() { return this.screenshot; } });
}
withCaptureAlias(Win.prototype);

/** Callable names on window handles (`desktop.windows()` items); used by the TypeError hint. */
const WINDOW_METHODS = Object.getOwnPropertyNames(Win.prototype).filter(
	name => name !== "constructor" && typeof Object.getOwnPropertyDescriptor(Win.prototype, name)?.value === "function",
);
/** Callable names on display handles from `desktop.display(id)`; they forward to the same window-level input and capture. */
const DISPLAY_METHODS = [
	"screenshot",
	"zoom",
	"locate",
	"click",
	"doubleClick",
	"move",
	"drag",
	"scroll",
	"type",
	"press",
	"holdKeys",
	"holdMouse",
];

// ---------------------------------------------------------------------------
// Worker core
// ---------------------------------------------------------------------------

class ComputerWorkerCore {
	#transport;
	#session;
	#runtime = new ComputerRuntime();
	#active = null;
	#closed = false;
	#desktop = null;

	constructor(transport) {
		this.#transport = transport;
		transport.onMessage(message => this.handle(message));
		this.#transport.send({ type: "ready" });
	}

	/** Routes one host command into the persistent worker state. */
	handle(message) {
		switch (message.type) {
			case "ping":
				this.#transport.send({ type: "pong", id: message.id });
				return;
			case "run":
				this.#run(message).catch(error =>
					this.#transport.send({ type: "result", id: message.id, ok: false, error: errorPayload(error) }),
				);
				return;
			case "capabilities":
				void this.#capabilities(message);
				return;
			case "abort":
				if (this.#active?.id === message.id) this.#active.ac.abort(new ToolAbortError());
				return;
			case "revoke-control":
				this.#active?.ac.abort(new ToolAbortError("Computer control revoked"));
				Promise.resolve(this.#session?.cancel("control_released")).then(() => {
					this.#transport.send({ type: "control-revoked", id: message.id });
				}).catch(error => {
					this.#transport.send({ type: "control-revoked", id: message.id, error: errorPayload(error) });
				});
				return;
			case "tool-reply":
				this.#deliverToolReply(message.id, message.reply);
				return;
			case "close":
				void this.#close();
		}
	}

	#ensureSession() {
		this.#session ??= createNativeSession();
		return this.#session;
	}

	async #run(message) {
		if (this.#closed) {
			this.#transport.send({
				type: "result",
				id: message.id,
				ok: false,
				error: errorPayload(new ToolError("Computer worker is closed")),
			});
			return;
		}
		if (this.#active) {
			this.#transport.send({
				type: "result",
				id: message.id,
				ok: false,
				error: errorPayload(new ToolError("Computer worker is busy")),
			});
			return;
		}
		const timeoutSignal = AbortSignal.timeout(message.timeoutMs);
		const ac = new AbortController();
		const runAc = new AbortController();
		const signal = AbortSignal.any([timeoutSignal, ac.signal, runAc.signal]);
		const active = { id: message.id, ac, signal, pendingTools: new Map() };
		this.#active = active;
		// Cancel synchronously while this run owns the native session, including
		// fire-and-forget operations still pending when the script returns.
		let nativeCancellation;
		const onNativeCancel = () => {
			if (this.#active === active && this.#session) {
				nativeCancellation = this.#session.cancel(timeoutSignal.aborted ? "run_timeout" : "run_aborted");
				nativeCancellation.catch(() => undefined);
			}
		};
		signal.addEventListener("abort", onNativeCancel, { once: true });
		const output = new RunOutput();
		const screenshots = [];
		const runContext = {
			signal,
			abort: error => ac.abort(error),
			readOnly: message.session.readOnly,
			snapshot: message.session,
			output,
			screenshots,
			confirmControl: reason => this.#confirmControl(active, reason),
			callTool: (name, args) => this.#callTool(active, name, args),
		};
		let returnValue;
		let failure;
		let completed = false;
		try {
			throwIfAborted(signal);
			const session = await this.#ensureSession(message.session);
			throwIfAborted(signal);
			const desktop = this.#createDesktopScope(session);
			this.#desktop = desktop;
			const wait = (msOrPredicate, options) => {
				const resolved =
					typeof msOrPredicate === "number"
						? undefined
						: {
								timeout: resolvePredicateTimeout(message.timeoutMs, options?.timeout),
								interval: options?.interval,
							};
				return waitForRun(msOrPredicate, signal, resolved);
			};
			// Scripts reach for `desktop.wait` as often as the bare `wait`.
			desktop.wait = wait;
			this.#runtime.setRunScope({
				desktop: bindRunFacade(desktop, signal),
				assert: (condition, text) => {
					if (!condition) throw new ToolError(text ?? "Assertion failed");
				},
				wait,
			});
			let rejectCancel;
			const cancelRejection = new Promise((_resolve, reject) => {
				rejectCancel = reject;
			});
			cancelRejection.catch(() => undefined);
			const onCancel = () => {
				rejectCancel(
					timeoutSignal.aborted
						? new ToolError(`Computer code execution timed out after ${message.timeoutMs}ms`)
						: abortError(signal),
				);
				const toolAbort = timeoutSignal.aborted
					? new ToolAbortError(undefined, { cause: timeoutSignal.reason })
					: abortError(signal);
				for (const pending of active.pendingTools.values()) pending.reject(toolAbort);
				active.pendingTools.clear();
			};
			if (signal.aborted) onCancel();
			else signal.addEventListener("abort", onCancel, { once: true });
			try {
				returnValue = await Promise.race([
					runContexts.run(runContext, () => this.#runCode(message, active, output)),
					cancelRejection,
				]);
				completed = true;
				await runContexts.run(runContext, () => this.#showInputResult(session, runContext));
				if (typeof returnValue === "function") {
					completed = false;
					throw new ToolError(
						"`code` returned a function even after it was called, so there is no value to report. Return a plain value, or send function source with `fn` (its arguments go in `args`).",
					);
				}
			} finally {
				signal.removeEventListener("abort", onCancel);
			}
		} catch (error) {
			failure = { error: hintWrongGlobal(error, this.#desktop) };
		} finally {
			// Successful completion retires outstanding native work but keeps an explicitly acquired grant; errors revoke it.
			signal.removeEventListener("abort", onNativeCancel);
			const retire = failure === undefined && !signal.aborted;
			// Fence pending polls and continuations before the host starts cleanup.
			runAc.abort(new ToolAbortError("Computer run ended"));
			// The host dispatches native calls on threads. Await cleanup before
			// publishing a result, otherwise late retirement can cancel the NEXT run.
			try {
				if (nativeCancellation) await nativeCancellation;
				else if (retire) await this.#session?.retire();
				else await this.#session?.cancel("run_failed");
			} finally {
				if (this.#active?.id === message.id) this.#active = null;
			}
		}
		if (failure !== undefined) {
			const payload = errorPayload(failure.error);
			if (runContext.pendingInput) payload.message += " (Input was already sent before this failure; take a screenshot before retrying.)";
			this.#transport.send({ type: "result", id: message.id, ok: false, error: payload });
			return;
		}
		if (completed) {
			let capabilities;
			try {
				capabilities = await (await this.#ensureSession(message.session)).capabilities();
			} catch (error) {
				this.#transport.send({ type: "result", id: message.id, ok: false, error: errorPayload(nativeError(error)) });
				return;
			}
			this.#transport.send({
				type: "result",
				id: message.id,
				ok: true,
				payload: {
					displays: fitDisplaysToFrame(output.finish()),
					returnValue: cloneSafe(returnValue),
					screenshots,
					capabilities,
				},
			});
		}
	}

	/** Raw input reports no effect, so show the target unless the script already looked. */
	async #showInputResult(session, context) {
		const target = context.pendingInput;
		if (!target) return;
		try {
			await sleep(400, context.signal);
			const frame = await nativeCall(context.signal, () => session.capture(target, captureCaps(context)));
			context.output.push({ type: "text", text: "Input was sent, not verified. Check this automatic screenshot shows the intended result before reporting success." });
			await emitScreenshot(context, frame);
		} catch (error) {
			throwIfAborted(context.signal);
			context.output.push({ type: "text", text: `Input was sent, not verified, and the automatic screenshot failed (${error.message}). Do not report success without observing the result.` });
		}
		context.pendingInput = undefined;
	}

	/** Runs `code`. A function value is called with the same scope object `fn` receives, so `code` holding `async ({ desktop }) => …` still runs. */
	async #runCode(message, active, output) {
		const value = await this.#runtime.run(message.code, `computer-run-${message.id}.js`, this.#runtimeHooks(active, output));
		if (typeof value !== "function") return value;
		output.push({
			type: "text",
			text: "`code` evaluated to a function, so it was called with { desktop, wait, assert } exactly as `fn` would be. Send function source with `fn` instead of `code`.",
		});
		return await value(this.#runtime.runScope());
	}

	/** Answers a capabilities request without running a script; never touches `#active`. */
	async #capabilities(message) {
		if (this.#closed) {
			this.#transport.send({
				type: "capabilities",
				id: message.id,
				ok: false,
				error: errorPayload(new ToolError("Computer worker is closed")),
			});
			return;
		}
		try {
			const session = await this.#ensureSession(message.session);
			const caps = await session.capabilities();
			const capabilities = { ...caps, browser: browserCapabilities(caps), help: "call help() for window, browser, ax and pointer signatures" };
			this.#transport.send({ type: "capabilities", id: message.id, ok: true, capabilities });
		} catch (error) {
			this.#transport.send({
				type: "capabilities",
				id: message.id,
				ok: false,
				error: errorPayload(error instanceof ToolAbortError ? error : nativeError(error)),
			});
		}
	}

	#runtimeHooks(active, output) {
		return {
			onText: chunk => {
				throwIfAborted(active.signal);
				output.pushText(chunk);
			},
			onDisplay: display => {
				throwIfAborted(active.signal);
				output.pushDisplay(display);
			},
			callTool: (name, args) => {
				throwIfAborted(active.signal);
				return this.#callTool(active, name, args);
			},
		};
	}

	async #callTool(active, name, args) {
		const id = `computer-tc-${active.id}-${randomUUID()}`;
		const pending = Promise.withResolvers();
		active.pendingTools.set(id, pending);
		this.#transport.send({ type: "tool-call", id, runId: active.id, name, args });
		return await pending.promise;
	}

	async #confirmControl(active, reason) {
		throwIfAborted(active.signal);
		const id = `computer-control-${active.id}-${randomUUID()}`;
		const pending = Promise.withResolvers();
		active.pendingTools.set(id, pending);
		this.#transport.send({ type: "control-request", id, runId: active.id, reason });
		return (await pending.promise) === true;
	}

	#deliverToolReply(id, reply) {
		const pending = this.#active?.pendingTools.get(id);
		if (!pending) return;
		this.#active?.pendingTools.delete(id);
		if (reply.ok) pending.resolve(reply.value);
		else pending.reject(replyError(reply.error));
	}

	#currentRunContext = () => {
		const context = runContexts.getStore();
		if (!context) throw new ToolError("no active computer run");
		return context;
	};

	#createDesktopScope(session) {
		const getContext = this.#currentRunContext;
		const makeWin = window => Object.assign(new Win(session, getContext, window), {
			binding: bindWindow(window, getContext().snapshot.sessionId),
		});
		const el = node => new El(session, getContext, node);
		const desktopTarget = new Win(session, getContext, {
			id: "desktop",
			app: "desktop",
			title: "desktop",
			x: 0,
			y: 0,
			width: 0,
			height: 0,
			focused: false,
		});
		return withCaptureAlias({
			help: desktopHelp,
			browser: {
				capabilities: async () => browserCapabilities(await nativeCall(getContext().signal, () => session.capabilities())),
				tabs: options => browserTabs(session, getContext(), options),
			},
			capabilities: async () => {
				const { signal } = getContext();
				return await nativeCall(signal, () => session.capabilities());
			},
			displays: async () => {
				const { signal } = getContext();
				return await nativeCall(signal, () => session.listDisplays());
			},
			display: async selector => {
				const { signal } = getContext();
				if (typeof selector !== "string" || !selector) throw new ToolError("display requires an id, 'active', or 'all'");
				if (selector !== "active" && selector !== "all") {
					const displays = await nativeCall(signal, () => session.listDisplays());
					if (!displays.some(display => display.id === selector)) throw new ToolError(`Unknown display: ${selector}`);
				}
				const target = new Win(session, getContext, {
					id: `display:${selector}`,
					app: "",
					title: "",
					x: 0,
					y: 0,
					width: 0,
					height: 0,
					focused: false,
				});
				return withCaptureAlias({
					id: selector,
					screenshot: target.screenshot.bind(target),
					zoom: target.zoom.bind(target),
					locate: target.locate.bind(target),
					click: target.click.bind(target),
					doubleClick: target.doubleClick.bind(target),
					move: target.move.bind(target),
					drag: target.drag.bind(target),
					scroll: target.scroll.bind(target),
					type: target.type.bind(target),
					press: target.press.bind(target),
					holdKeys: target.holdKeys.bind(target),
					holdMouse: target.holdMouse.bind(target),
					mouseDown: target.mouseDown.bind(target),
					mouseUp: target.mouseUp.bind(target),
					keyDown: target.keyDown.bind(target),
					keyUp: target.keyUp.bind(target),
					paste: target.paste.bind(target),
					ocr: target.ocr.bind(target),
					findText: target.findText.bind(target),
				});
			},
			apps: {
				list: async options => {
					const { signal } = getContext();
					return await nativeCall(signal, () => session.listApplications(options));
				},
				open: async (id, options) => {
					const context = getContext();
					guardRun(context, "apps.open");
					return await nativeCall(context.signal, () => session.openApplication(id, options));
				},
				quit: async (id, options = {}) => {
					const context = getContext();
					guardRun(context, "apps.quit");
					strictObject(options, ["force"], "apps.quit options");
					return await nativeCall(context.signal, () => session.quitApplication(String(id), options.force === true));
				},
			},
			openUrl: async url => {
				const context = getContext();
				guardRun(context, "openUrl");
				if (typeof url !== "string" || !url.trim()) throw new ToolError("desktop.openUrl(url) requires a non-empty URL");
				await nativeCall(context.signal, () => session.openUrl(url));
			},
			openPath: async filePath => {
				const context = getContext();
				guardRun(context, "openPath");
				if (typeof filePath !== "string" || !filePath.trim()) throw new ToolError("desktop.openPath(path) requires a non-empty path");
				await nativeCall(context.signal, () => session.openPath(filePath));
			},
			cursorPosition: async () => {
				const { signal } = getContext();
				return await nativeCall(signal, () => session.cursorPosition());
			},
			control: {
				acquire: async options => {
					const context = getContext();
					guardRun(context, "control.acquire");
					strictObject(options, ["reason"], "control.acquire");
					if (typeof options.reason !== "string" || !options.reason.trim()) {
						throw new ToolError("control.acquire requires a non-empty reason");
					}
					if ((await nativeCall(context.signal, () => session.controlState())).active) return { active: true };
					const approved = await context.confirmControl(options.reason);
					throwIfAborted(context.signal);
					if (!approved) return { active: false };
					return await nativeCall(context.signal, () => session.acquireControl());
				},
				release: async () => {
					const context = getContext();
					guardRun(context, "control.release");
					await nativeCall(context.signal, () => session.releaseControl());
				},
				state: async () => {
					const { signal } = getContext();
					return await nativeCall(signal, () => session.controlState());
				},
			},
			windows: async selector => {
				const { signal, snapshot } = getContext();
				const filter = windowFilter(selector, snapshot.sessionId);
				const listing = await listWindowSnapshot(session, signal, snapshot.runtimeIdentity);
				// Preserve the listing's flat geometry alongside the usual window helpers.
				return listing.windows.filter(window => matchesFilter(window, filter)).map(window => Object.assign(makeWin(window), window));
			},
			window: async selector => {
				const context = getContext();
				const filter = windowFilter(typeof selector === "string" || typeof selector === "number" ? { id: selector } : selector, context.snapshot.sessionId);
				if (filter.id !== undefined) {
					const id = String(filter.id);
					let window;
					try {
						window = await nativeCall(context.signal, () => session.getWindow(id));
					} catch (error) {
						if (!(error instanceof ToolError)) throw error;
						throw windowFailure("window_unavailable", error.message, { id });
					}
					if (!matchesFilter(window, filter)) {
						throw windowFailure("window_mismatch", `Window ${id} no longer matches the requested identity or filters. Refresh windows(); no sibling was substituted.`, { id });
					}
					return makeWin(window);
				}
				const snapshot = await listWindowSnapshot(session, context.signal, context.snapshot.runtimeIdentity);
				const matches = snapshot.windows.filter(window => matchesFilter(window, filter));
				if (matches.length !== 1 || snapshot.truncated) {
					const candidates = matches.map(({ id, app, pid, title, focused }) => ({ id, app, pid, title, focused }));
					const lines = candidates.map(window => `${window.id} ${window.app} ${JSON.stringify(window.title)} (pid ${window.pid ?? "unknown"})`).join("\n");
					const reason = matches.length === 0 ? "no window matches" : matches.length > 1 ? "multiple windows match" : "cannot verify uniqueness for";
					throw windowFailure(snapshot.truncated ? "window_listing_truncated" : matches.length ? "ambiguous_window" : "window_not_found",
						`${reason} ${JSON.stringify(selector)}${lines ? `:\n${lines}\n` : " "}${describeWindowSnapshot(snapshot)}`,
						{ candidates, truncated: snapshot.truncated, limit: snapshot.limit, listed: snapshot.windows.length });
				}
				return makeWin(matches[0]);
			},
			focusedWindow: async () => {
				const { signal } = getContext();
				const window = (await nativeCall(signal, () => session.listWindows())).find(candidate => candidate.focused);
				return window ? makeWin(window) : null;
			},
			screenshot: options => captureScreenshot(session, getContext, "desktop", options),
			zoom: desktopTarget.zoom.bind(desktopTarget),
			locate: desktopTarget.locate.bind(desktopTarget),
			click: desktopTarget.click.bind(desktopTarget),
			doubleClick: desktopTarget.doubleClick.bind(desktopTarget),
			move: desktopTarget.move.bind(desktopTarget),
			drag: desktopTarget.drag.bind(desktopTarget),
			scroll: desktopTarget.scroll.bind(desktopTarget),
			type: desktopTarget.type.bind(desktopTarget),
			press: desktopTarget.press.bind(desktopTarget),
			holdKeys: desktopTarget.holdKeys.bind(desktopTarget),
			holdMouse: desktopTarget.holdMouse.bind(desktopTarget),
			mouseDown: desktopTarget.mouseDown.bind(desktopTarget),
			mouseUp: desktopTarget.mouseUp.bind(desktopTarget),
			keyDown: desktopTarget.keyDown.bind(desktopTarget),
			keyUp: desktopTarget.keyUp.bind(desktopTarget),
			paste: desktopTarget.paste.bind(desktopTarget),
			ocr: desktopTarget.ocr.bind(desktopTarget),
			findText: desktopTarget.findText.bind(desktopTarget),
			elementAt: async (x, y) => {
				const { signal } = getContext();
				[x, y] = pointerArgs("elementAt", "desktop", x, y);
				const node = await nativeCall(signal, () => session.axElementAt("desktop", x, y));
				return node ? el(node) : null;
			},
			focusedElement: async () => {
				const { signal } = getContext();
				const node = await nativeCall(signal, () => session.axFocused());
				return node ? el(node) : null;
			},
			ref: ref => refPromise(session, getContext, ref),
			clipboard: {
				read: async () => {
					const { signal } = getContext();
					return await nativeCall(signal, () => native("clipboardRead"));
				},
				write: async text => {
					const context = getContext();
					guardRun(context, "clipboard.write");
					await nativeCall(context.signal, () => native("clipboardWrite", { text }));
				},
				readImage: async () => {
					const { signal } = getContext();
					return await nativeCall(signal, () => native("clipboardReadImage"));
				},
				writeImage: async input => {
					const context = getContext();
					guardRun(context, "clipboard.writeImage");
					if (typeof input === "string") {
						await nativeCall(context.signal, () => native("clipboardWriteImage", { path: input }));
					} else if (input && typeof input === "object" && !Array.isArray(input)) {
						strictObject(input, ["data", "path"], "clipboard.writeImage");
						await nativeCall(context.signal, () => native("clipboardWriteImage", input));
					} else {
						throw new ToolError("clipboard.writeImage requires a file path or {data | path}");
					}
				},
			},
			task: {
				start: async (taskId, goal) => {
					const context = getContext();
					guardRun(context, "task.start");
					return await nativeCall(context.signal, () => session.taskStart(taskId, goal));
				},
				get: async taskId => {
					const { signal } = getContext();
					return await nativeCall(signal, () => session.taskGet(taskId));
				},
				list: async () => {
					const { signal } = getContext();
					return await nativeCall(signal, () => session.taskList());
				},
				recordStep: async (taskId, step) => {
					const context = getContext();
					guardRun(context, "task.recordStep");
					return await nativeCall(context.signal, () => session.taskRecordStep(taskId, step));
				},
				block: async req => {
					const context = getContext();
					guardRun(context, "task.block");
					return await nativeCall(context.signal, () => session.taskBlock(req));
				},
				resume: async (taskId, answer) => {
					const context = getContext();
					guardRun(context, "task.resume");
					return await nativeCall(context.signal, () => session.taskResume(taskId, answer));
				},
				complete: async (taskId, evidence = null) => {
					const context = getContext();
					guardRun(context, "task.complete");
					return await nativeCall(context.signal, () => session.taskComplete(taskId, evidence));
				},
			},
		});
	}

	async #close() {
		if (this.#closed) return;
		this.#closed = true;
		this.#active?.ac.abort(new ToolAbortError());
		this.#session = undefined;
		this.#transport.send({ type: "closed" });
		this.#transport.close();
	}
}

// ---------------------------------------------------------------------------
// Entry: line-delimited JSON over stdin/stdout
// ---------------------------------------------------------------------------

// Prevent stray unawaited promises in user scripts (e.g. returning `[win.ref(id)]`)
// from crashing the persistent worker process.
process.on("unhandledRejection", reason => {
	const message = reason instanceof Error ? reason.message : String(reason);
	process.stderr.write(`computer worker: unhandled rejection: ${message}\n`);
});

let inboundHandler = null;

const core = new ComputerWorkerCore({
	send: message => writeLine(message),
	onMessage: handler => {
		inboundHandler = handler;
	},
	close: () => {
		process.stdin.pause();
		protocolOut("", () => process.exit(0));
	},
});

const lines = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
lines.on("line", line => {
	if (!line.trim()) return;
	let message;
	try {
		message = JSON.parse(line);
	} catch (error) {
		process.stderr.write(`computer worker: invalid protocol line: ${error.message}\n`);
		return;
	}
	if (message === null || typeof message !== "object") {
		process.stderr.write("computer worker: protocol line is not an object\n");
		return;
	}
	if (message.type === "native-result") {
		settleNative(message);
		return;
	}
	inboundHandler?.(message);
});
lines.on("close", () => process.exit(0));

export { core as _computerWorkerCore };
