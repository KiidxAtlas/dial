import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import test from "node:test";
import { fileURLToPath } from "node:url";

async function startWorker(t) {
	const worker = spawn(process.execPath, [fileURLToPath(new URL("worker.mjs", import.meta.url))], {
		stdio: ["pipe", "pipe", "inherit"],
	});
	t.after(() => worker.kill());
	const lines = createInterface({ input: worker.stdout })[Symbol.asyncIterator]();
	const receive = async () => JSON.parse((await lines.next()).value);
	const send = message => worker.stdin.write(`${JSON.stringify(message)}\n`);
	const reply = (request, value) => send({ type: "native-result", id: request.id, ok: true, value });
	assert.equal((await receive()).type, "ready");
	return { receive, send, reply };
}

test("a native abort fences even caught retries without cancelling the next run", { timeout: 5000 }, async t => {
	const { receive, send, reply } = await startWorker(t);
	const run = (id, code) => send({ type: "run", id, timeoutMs: 10000, session: { readOnly: false }, code });
	run("interrupted", `try { await desktop.press("Enter"); } catch { await desktop.press("Enter"); }`);
	const input = await receive();
	assert.equal(input.method, "keyChord");
	send({ type: "native-result", id: input.id, ok: false, error: { isAbort: true, message: "user took control" } });
	const cancel = await receive();
	assert.equal(cancel.method, "cancel");
	reply(cancel);
	const failure = await receive();
	assert.equal(failure.error.isAbort, true);
	assert.equal(failure.error.message, "user took control");
	run("later", `return await desktop.windows()`);
	const listing = await receive();
	assert.equal(listing.method, "listWindows");
	reply(listing, { windows: [] });
	reply(await receive());
	reply(await receive(), {});
	assert.equal((await receive()).ok, true);
});

test("desktop.wait is the same helper as wait", { timeout: 5000 }, async t => {
	const { receive, send, reply } = await startWorker(t);
	send({ type: "run", id: "w", timeoutMs: 10000, session: { readOnly: false }, code: `await desktop.wait(1); return "ok"` });
	let message = await receive();
	while (message.type !== "result") {
		reply(message, {});
		message = await receive();
	}
	assert.equal(message.ok, true, message.error?.message);
});

test("invalid apps and pointer calls explain the signature before native dispatch", { timeout: 5000 }, async t => {
	const { receive, send, reply } = await startWorker(t);
	for (const [code, hint] of [
		["await desktop.apps()", /desktop\.apps\.list\(\)/],
		["await desktop.click({x: 1})", /two finite numbers/],
		["await desktop.click({x: 1, y: 2}, 3)", /options/],
		["await desktop.click({x: 1, y: 2, target:'other'})", /target/],
		["await desktop.scroll({x: 1, y: 2, dy:1})", /dy/],
		["await desktop.drag([[1,2,3],[4,5]])", /pair/],
		["await desktop.move({x:1,y:2}, {})", /options/],
		["await desktop.browser.tabs({app:'Browser',windowId:[1]})", /windowId/],
		["await desktop.drag([[1,2],{x:NaN,y:1}])", /two finite numbers/],
		["await desktop.move(1, Infinity)", /two finite numbers/],
	]) {
		send({ type: "run", id: code, timeoutMs: 10000, session: { readOnly: false }, code });
		const cancel = await receive();
		assert.equal(cancel.method, "cancel", code);
		reply(cancel);
		assert.match((await receive()).error.message, hint);
	}
});

test("point and positional forms dispatch equivalent native requests on the requested target", { timeout: 5000 }, async t => {
	const { receive, send, reply } = await startWorker(t);
	send({ type: "run", id: "points", timeoutMs: 5000, session: { readOnly: false }, code: `
		const p = { x: 0, y: 23 };
		await desktop.click(p, { button: 'right' });
		await desktop.click(0, 23, { button: 'right' });
		await desktop.doubleClick(p);
		await desktop.move(p);
		await desktop.scroll(p, { dy: -4 });
		await desktop.drag([p, [10, 42]]);
		await desktop.holdMouse(p, { duration: 0.1 });
		await desktop.elementAt(p);
		await (await desktop.display('active')).click(p);
		await (await desktop.window('7')).click({ ...p, target: '7' });
	` });
	const point = { target: "desktop", x: 0, y: 23 };
	const frame = { target: "7", data: "iVBORw0KGgo=", mimeType: "image/png", width: 1, height: 1, sourceWidth: 1, sourceHeight: 1, coordinateWidth: 1, coordinateHeight: 1 };
	for (const [method, args, value] of [
		...[1, 2].map(() => ["click", { ...point, opts: { button: "right" } }]),
		["click", { ...point, opts: { count: 2 } }],
		["moveMouse", { ...point, opts: {} }],
		["scroll", { ...point, dx: 0, dy: -4, opts: {} }],
		["drag", { target: "desktop", path: [{x: 0, y: 23}, {x: 10, y: 42}], opts: {} }],
		["holdMouse", { ...point, options: { duration: 0.1 } }],
		["axElementAt", point, null],
		["click", { ...point, target: "display:active", opts: {} }],
		["getWindow", { id: "7" }, { id: "7", pid: 123 }],
		["click", { ...point, target: "7", opts: {} }],
		// Input was sent without looking afterwards, so the last target is captured.
		["capture", { target: "7", caps: {} }, frame],
		["retire", {}], ["capabilities", {}, {}],
	]) {
		const request = await receive();
		assert.equal(request.method, method);
		assert.deepEqual(request.args, args);
		reply(request, value);
	}
	const result = await receive();
	assert.equal(result.ok, true);
	assert.match(JSON.stringify(result.payload.displays), /Input was sent, not verified/);
	assert.equal(result.payload.screenshots.length, 1);
});

test("browser discovery excludes page tabs and reports unavailable URLs without falling back to title", { timeout: 5000 }, async t => {
	const { receive, send, reply } = await startWorker(t);
	send({ type: "run", id: "tabs", timeoutMs: 5000, session: { readOnly: true }, code: `
		assert(desktop.help('browser').some(s => s.includes('browser.tabs')));
		return await desktop.browser.tabs({app: 'Browser', titleContains:'test', urlContains:'example.org'});
	` });
	const listing = await receive();
	assert.equal(listing.method, "listWindows");
	reply(listing, { windows: [{app: "Not Browser", id: "0"}, {app: "Browser", id: "1"}] });
	const tree = await receive();
	assert.equal(tree.method, "axSnapshot");
	assert.equal(tree.args.target, "1");
	assert.equal(tree.args.opts.format, "json");
	const rows = [
		["window", null, 0], ["webarea", "e0", 1], ["tabgroup", "e1", 2], ["radio", "e2", 3],
		["tabgroup", "e0", 1], ["radio", "e4", 2], ["tab", "e4", 2], ["tab", "e4", 2],
		["documentweb", "e0", 1], ["tabgroup", "e8", 2], ["tab", "e9", 3],
	];
	reply(tree, { nodes: rows.map(([role, parentRef, depth], i) => ({role, parentRef, depth, title:"Test", ref:`e${i}`})), truncated: true });
	for (const [reference, attrs] of [["e5", []], ["e6", [["AXURL", "https://example.org/"]]], ["e7", [["url", "https://example.net/"]]]]) {
		const request = await receive();
		assert.equal(request.method, "axAttributes");
		assert.equal(request.args.reference, reference);
		reply(request, attrs);
	}
	reply(await receive());
	reply(await receive(), {});
	const result = (await receive()).payload.returnValue;
	assert.deepEqual(result.tabs, [{windowId:"1", ref:"e6", title:"Test"}]);
	assert.deepEqual(result.issues.map(issue => issue.code), ["partial_tree", "url_unavailable"]);
});

test("a pending poll cannot issue input while the host retires the run", { timeout: 5000 }, async t => {
	const { receive, send, reply } = await startWorker(t);
	send({
		type: "run", id: "first", timeoutMs: 10000, session: { readOnly: false },
		code: `void wait(async () => {
			await desktop.focusedWindow();
			await desktop.press("Enter");
			return true;
		});`,
	});
	const listing = await receive();
	assert.equal(listing.method, "listWindows");
	const retire = await receive();
	assert.equal(retire.method, "retire");
	reply(listing, []);
	// Drain a full stdio turn before acknowledging retirement. Any input
	// forwarded by the resumed predicate would precede the second pong.
	for (const id of [1, 2]) {
		send({ type: "ping", id });
		assert.deepEqual(await receive(), { type: "pong", id });
	}
	reply(retire);
	const capabilities = await receive();
	assert.equal(capabilities.method, "capabilities");
	reply(capabilities, {});
	assert.equal((await receive()).ok, true);
});

test("structured AX separates failure hints from tab titles and raw query data", {timeout:5000}, async t => {
	const { receive, send, reply } = await startWorker(t);
	send({ type:"run", id:"ax", timeoutMs:5000, session:{readOnly:true}, code:`
		const w = await desktop.window('7');
		const states = [];
		for (let i = 0; i < 3; i++) states.push((await w.ax({format:'json'})).pageState.status);
		return [await w.ax(), states, await w.axQuery({role:'tab'})];
	` });
	const tab = {role:"tab", title:"Aw, Snap!", ref:"e2", value:"1", selected:true, actions:["press"]};
	for (const [method, data] of [
		["getWindow", {id:"7", pid:123}],
		["axSnapshot", {nodes:[tab, {role:"button", title:"Reload"}]}],
		["axSnapshot", {nodes:[{role:"heading", title:"This site can’t be reached"}]}],
		["axSnapshot", {nodes:[{role:"statictext", value:"Aw, Snap!"}]}],
		["axSnapshot", {text:"plain"}], ["axQuery", [tab]], ["retire"], ["capabilities", {}],
	]) {
		const req = await receive();
		assert.equal(req.method, method);
		reply(req, data);
	}
	assert.deepEqual((await receive()).payload.returnValue, ["plain", ["unknown", "error", "crashed"], [tab]]);
});

test("element activation chooses a single route before dispatch and never retries unknown effects", {timeout:5000}, async t => {
	const { receive, send, reply } = await startWorker(t);
	for (const [actions, method] of [[["AXShowMenu"], "verifiedActivationClick"], [["AXPress"], "verifiedPress"], [null,"verifiedPress"]]) {
		const node = {ref:"e3", nativeRole:"AXRadioButton", actions, windowId:"7", selected:false};
		const expect = {selected:true, timeoutMs:100};
		send({type:"run", id:method, timeoutMs:5000, session:{readOnly:false}, code:`return (await desktop.ref("e3")).activate({fallback:'click', expect:${JSON.stringify(expect)}})`});
		for (const [name, data] of [["axNode",node], ["axNode",node], [method,{outcome:"unknown"}], ["retire"], ["capabilities",{}]]) {
			const req = await receive();
			assert.equal(req.method, name);
			if (name === method) assert.deepEqual(req.args,{target:"7",elementRef:"e3",expect});
			reply(req,data);
		}
		assert.equal((await receive()).payload.returnValue.outcome,"unknown");
	}
});

test("activation refuses invalid expectations and read-only input before dispatch", {timeout:5000}, async t => {
	const {receive, send, reply} = await startWorker(t);
	for (const [readOnly, options] of [[true,{}],[false,{fallback:"click"}],[false,{expect:{selected:"true"}}],[false,{expect:{timeoutMs:500}}],[false,{expect:{elementQuery:{limit:1}}}]]) {
		send({type:"run",id:"bad",timeoutMs:5000,session:{readOnly},code:`await (await desktop.ref("e3")).activate(${JSON.stringify(options)})`});
		const node = await receive();
		assert.equal(node.method,"axNode");
		reply(node,{ref:"e3"});
		const cancel = await receive();
		assert.equal(cancel.method,"cancel");
		reply(cancel);
		assert.equal((await receive()).ok,false);
	}
});

test("ref() proxies all El methods, scroll accepts 3-arg point+delta+options, and press rejects AX refs clearly", { timeout: 5000 }, async t => {
	const { receive, send, reply } = await startWorker(t);
	send({
		type: "run",
		id: "ref-proxy",
		timeoutMs: 5000,
		session: { readOnly: false },
		code: `
			const w = await desktop.window('7');
			const actions = await w.ref('e1').actions();
			const attrs = await w.ref('e1').attributes();
			const parent = await desktop.ref('e1').parent();
			await w.scroll({ x: 10, y: 20 }, { dy: -5 }, { takeover: true });
			return { actions, attrs, parentRef: parent.ref };
		`,
	});
	const node = { ref: "e1", role: "link", actions: ["AXShowMenu"] };
	const parentNode = { ref: "e0", role: "group" };
	const frame = { target: "7", data: "iVBORw0KGgo=", mimeType: "image/png", width: 1, height: 1, sourceWidth: 1, sourceHeight: 1, coordinateWidth: 1, coordinateHeight: 1 };
	for (const [method, value, check] of [
		["getWindow", { id: "7", pid: 123 }],
		["axNode", node],
		["axNode", node],
		["axNode", node],
		["axAttributes", [["AXURL", "https://example.org"]]],
		["axNode", node],
		["axParent", parentNode],
		["scroll", undefined, args => assert.deepEqual(args, { target: "7", x: 10, y: 20, dx: 0, dy: -5, opts: { takeover: true } })],
		["retire", undefined],
		["capabilities", {}],
	]) {
		const req = await receive();
		assert.equal(req.method, method);
		if (check) check(req.args);
		reply(req, value);
	}
	const result = await receive();
	assert.equal(result.ok, true, result.error?.message);
	assert.deepEqual(result.payload.returnValue, {
		actions: ["AXShowMenu"],
		attrs: { AXURL: "https://example.org" },
		parentRef: "e0",
	});

	// Returning an unawaited ref() inside an array must not crash the worker.
	send({
		type: "run",
		id: "unawaited-ref",
		timeoutMs: 5000,
		session: { readOnly: true },
		code: `const w = await desktop.window('7'); return ["ok", w.ref('e1')];`,
	});
	const getWin = await receive();
	assert.equal(getWin.method, "getWindow");
	reply(getWin, { id: "7", pid: 123 });
	const pendingAx = await receive();
	assert.equal(pendingAx.method, "axNode");
	const retire = await receive();
	assert.equal(retire.method, "retire");
	reply(retire);
	const caps = await receive();
	assert.equal(caps.method, "capabilities");
	reply(caps, {});
	const res2 = await receive();
	assert.equal(res2.ok, true);
	// Rejecting the stale axNode after run completion must not crash the worker.
	send({ type: "native-result", id: pendingAx.id, ok: false, error: { message: "aborted" } });

	// Window press() with an AX ref id gives a clear error instead of 'unsupported key'.
	send({
		type: "run",
		id: "press-ref",
		timeoutMs: 5000,
		session: { readOnly: false },
		code: `const w = await desktop.window('7'); await w.press('e608');`,
	});
	const getWin2 = await receive();
	assert.equal(getWin2.method, "getWindow");
	reply(getWin2, { id: "7", pid: 123 });
	const cancel = await receive();
	assert.equal(cancel.method, "cancel");
	reply(cancel);
	const res3 = await receive();
	assert.equal(res3.ok, false);
	assert.match(res3.error.message, /win\.ref\("e608"\)\.press\(\)/);

	// Oversized multi-screenshot runs trim oldest inline images to stay within the IPC frame limit.
	send({
		type: "run",
		id: "many-shots",
		timeoutMs: 10000,
		session: { readOnly: true },
		code: `
			const w = await desktop.window('7');
			for (let i = 0; i < 4; i++) await w.screenshot({ preview: true });
			return "done";
		`,
	});
	const bigData = "A".repeat(3 * 1024 * 1024);
	const bigFrame = { ...frame, data: bigData };
	for (const [method, value] of [
		["getWindow", { id: "7", pid: 123 }],
		["capture", { ...bigFrame, data: `1${bigData.slice(1)}` }],
		["capture", { ...bigFrame, data: `2${bigData.slice(1)}` }],
		["capture", { ...bigFrame, data: `3${bigData.slice(1)}` }],
		["capture", { ...bigFrame, data: `4${bigData.slice(1)}` }],
		["retire", undefined],
		["capabilities", {}],
	]) {
		const req = await receive();
		assert.equal(req.method, method);
		reply(req, value);
	}
	const res4 = await receive();
	assert.equal(res4.ok, true);
	const images = res4.payload.displays.filter(d => d.type === "image");
	assert.equal(images.length, 2, "keeps newest images within 8 MB budget");
	assert.equal(images.at(-1).data[0], "4", "keeps the most recent screenshot");
	assert.ok(
		res4.payload.displays.some(d => d.type === "text" && d.text.includes("earlier inline screenshot omitted")),
		"notes omitted earlier screenshots",
	);
});

test("el.fill falls back to click+type on web content, el.activate clicks non-AXPress links, and win.dialogs/batch/annotate work", { timeout: 5000 }, async t => {
	const { receive, send, reply } = await startWorker(t);
	const selectAllKey = process.platform === "darwin" ? "Meta" : "Ctrl";
	const expectedTakeover = process.platform === "darwin" ? { takeover: true } : {};

	// 1. el.fill() web fallback + submit
	send({
		type: "run",
		id: "el-fill-web",
		timeoutMs: 5000,
		session: { readOnly: false },
		code: `
			const res = await desktop.ref("e10").fill("hello", { submit: true });
			return res;
		`,
	});
	const n1 = await receive();
	assert.equal(n1.method, "axNode");
	reply(n1, { ref: "e10", windowId: "7", role: "textfield" });
	const sv = await receive();
	assert.equal(sv.method, "axSetValue");
	send({ type: "native-result", id: sv.id, ok: false, error: { message: "AX text writes cannot be verified in web content" } });
	for (const [method, value, check] of [
		["axNode", { ref: "e10", windowId: "7", role: "textfield" }],
		["axClick", undefined, args => assert.deepEqual(args, { reference: "e10", opts: expectedTakeover })],
		["keyChord", undefined, args => assert.deepEqual(args, { target: "7", keys: [selectAllKey, "a"], opts: expectedTakeover })],
		["typeText", undefined, args => assert.deepEqual(args, { target: "7", text: "hello", opts: expectedTakeover })],
		["keyChord", undefined, args => assert.deepEqual(args, { target: "7", keys: ["Enter"], opts: expectedTakeover })],
		["capture", { target: "7", data: "iVBORw0KGgo=", mimeType: "image/png", width: 1, height: 1, sourceWidth: 1, sourceHeight: 1, coordinateWidth: 1, coordinateHeight: 1 }],
		["retire", undefined],
		["capabilities", {}],
	]) {
		const req = await receive();
		assert.equal(req.method, method);
		if (check) check(req.args);
		reply(req, value);
	}
	const fillRes = await receive();
	assert.equal(fillRes.ok, true, fillRes.error?.message);
	assert.deepEqual(fillRes.payload.returnValue, { method: "keyboard", submitted: true });

	// 2. Unverified el.activate() on a web link without AXPress automatically clicks
	send({
		type: "run",
		id: "el-activate-link",
		timeoutMs: 5000,
		session: { readOnly: false },
		code: `return await desktop.ref("e11").activate();`,
	});
	const frame = { target: "7", data: "iVBORw0KGgo=", mimeType: "image/png", width: 1, height: 1, sourceWidth: 1, sourceHeight: 1, coordinateWidth: 1, coordinateHeight: 1 };
	for (const [method, value] of [
		["axNode", { ref: "e11", windowId: "7", nativeRole: "AXLink", actions: ["AXShowMenu", "AXScrollToVisible"] }],
		["axNode", { ref: "e11", windowId: "7", nativeRole: "AXLink", actions: ["AXShowMenu", "AXScrollToVisible"] }],
		["axClick", undefined],
		["capture", frame],
		["retire", undefined],
		["capabilities", {}],
	]) {
		const req = await receive();
		assert.equal(req.method, method);
		reply(req, value);
	}
	const actRes = await receive();
	assert.equal(actRes.ok, true, actRes.error?.message);
	assert.deepEqual(actRes.payload.returnValue, { outcome: "dispatched", method: "click", inputSent: true });

	// 3. win.batch() propagates takeover and stops early when a new dialog/sheet opens
	send({
		type: "run",
		id: "win-batch-dialog",
		timeoutMs: 5000,
		session: { readOnly: false },
		code: `
			const w = await desktop.window("7");
			const out = await w.batch([
				{ action: "press", chord: "Meta+s" },
				{ action: "type", text: "should-not-run" },
			], { takeover: true });
			const shot = await w.screenshot({ annotate: true, preview: true });
			return { completed: out.completed, total: out.total, stoppedForDialog: out.stoppedForDialog, dialogIds: out.dialogs.map(d => d.id), hasAx: Boolean(shot.ax) };
		`,
	});
	const baseWindows = [{ id: "7", pid: 123, app: "App", title: "Main", focused: true }];
	const dialogWindow = { id: "8", pid: 123, app: "App", title: "Save As", focused: true };
	for (const [method, value, check] of [
		["getWindow", baseWindows[0]],
		["listWindows", { windows: baseWindows }],
		[
			"batch",
			{ completed: 1, total: 2, stoppedForDialog: true, dialogs: [dialogWindow] },
			args => {
				assert.equal(args.target, "7");
				assert.deepEqual(args.steps, [
					{ action: "press", keys: ["Meta", "s"] },
					{ action: "type", text: "should-not-run" },
				]);
				assert.deepEqual(args.options, { takeover: true, stopOnDialog: true });
			},
		],
		["observe", { capture: frame, accessibility: { text: "[e1] button Save", nodeCount: 1, truncated: false, visualRegions: [{ id: "v1", x: 10, y: 10, width: 40, height: 20, cx: 30, cy: 20 }] } }, args => assert.equal(args.axOptions.annotate, true)],
		["retire", undefined],
		["capabilities", {}],
	]) {
		const req = await receive();
		assert.equal(req.method, method);
		if (check) check(req.args);
		reply(req, value);
	}
	const batchRes = await receive();
	assert.equal(batchRes.ok, true, batchRes.error?.message);
	assert.deepEqual(batchRes.payload.returnValue, {
		completed: 1,
		total: 2,
		stoppedForDialog: true,
		dialogIds: ["8"],
		hasAx: true,
	});

	// 4. win.waitUntil({changed}) uses captureDiff and screenshot({skipUnchanged: true}) omits duplicate images
	send({
		type: "run",
		id: "wait-until-and-skip-unchanged",
		timeoutMs: 5000,
		session: { readOnly: true },
		code: `
			const w = await desktop.window("7");
			const waited = await w.waitUntil({ changed: true }, { pollMs: 25, timeoutMs: 2000 });
			const shot = await w.screenshot({ skipUnchanged: true, preview: true });
			return { matched: waited.matched, ratio: waited.diff.changeRatio, unchanged: shot.unchanged };
		`,
	});
	for (const [method, value] of [
		["getWindow", baseWindows[0]],
		["captureDiff", { changed: false, changeRatio: 0, width: 100, height: 100, fingerprint: "aaa" }],
		["captureDiff", { changed: false, changeRatio: 0.0001, width: 100, height: 100, fingerprint: "aaa" }],
		["captureDiff", { changed: true, changeRatio: 0.12, width: 100, height: 100, fingerprint: "bbb" }],
		["capture", { ...frame, changed: false, changeRatio: 0.0, fingerprint: "bbb" }],
		["retire", undefined],
		["capabilities", {}],
	]) {
		const req = await receive();
		assert.equal(req.method, method);
		reply(req, value);
	}
	const waitRes = await receive();
	assert.equal(waitRes.ok, true, waitRes.error?.message);
	assert.deepEqual(waitRes.payload.returnValue, { matched: true, ratio: 0.12, unchanged: true });
	assert.equal(
		waitRes.payload.displays.filter(d => d.type === "image").length,
		0,
		"skipUnchanged omits duplicate PNG image from model displays",
	);

	// 5. Standard capabilities: window management, cursorPosition, split mouse/key, paste, ocr/findText, scrollIntoView, apps.quit, openUrl
	send({
		type: "run",
		id: "standard-computer-use-apis",
		timeoutMs: 5000,
		session: { readOnly: false },
		code: `
			const pos = await desktop.cursorPosition();
			const w = await desktop.window("7");
			await w.setBounds({ x: 50, y: 60, width: 900, height: 700 });
			await w.minimize();
			await w.restore();
			await w.maximize();
			await w.mouseDown(10, 20, { takeover: true });
			await w.mouseUp(30, 40, { takeover: true });
			await w.keyDown("Shift", { takeover: true });
			await w.keyUp("Shift", { takeover: true });
			await w.paste("hello world", { settleMs: 0, takeover: true });
			const hits = await w.findText("save");
			const el = await w.ref("e9");
			const scrolled = await el.scrollIntoView();
			const quitOk = await desktop.apps.quit("Notes");
			await desktop.openUrl("https://example.com");
			const clipImg = await desktop.clipboard.readImage();
			return { pos, hitCount: hits.length, hitCx: hits[0]?.cx, scrollMethod: scrolled.method, quitOk, clipImgW: clipImg?.width };
		`,
	});
	const pasteChord = process.platform === "darwin" ? ["Meta", "v"] : ["Ctrl", "v"];
	for (const [method, value, check] of [
		["cursorPosition", { x: 120, y: 340 }],
		["getWindow", baseWindows[0]],
		["setWindowBounds", { ...baseWindows[0], x: 50, y: 60, width: 900, height: 700 }],
		["windowAction", null, args => assert.equal(args.action, "minimize")],
		["windowAction", null, args => assert.equal(args.action, "restore")],
		["windowAction", null, args => assert.equal(args.action, "maximize")],
		["mouseDown", null, args => assert.deepEqual([args.x, args.y], [10, 20])],
		["mouseUp", null, args => assert.deepEqual([args.x, args.y], [30, 40])],
		["keyDown", null, args => assert.equal(args.key, "Shift")],
		["keyUp", null, args => assert.equal(args.key, "Shift")],
		["clipboardRead", "prior clipboard"],
		["clipboardWrite", null, args => assert.equal(args.text, "hello world")],
		["keyChord", null, args => assert.deepEqual(args.keys, pasteChord)],
		["clipboardWrite", null, args => assert.equal(args.text, "prior clipboard")],
		["ocr", { text: "Save Document\nCancel", lines: [{ text: "Save Document", x: 10, y: 20, width: 80, height: 20, cx: 50, cy: 30 }, { text: "Cancel", x: 100, y: 20, width: 50, height: 20, cx: 125, cy: 30 }], width: 200, height: 100, engine: "test" }],
		["axNode", { ref: "e9", windowId: "7", role: "button", nativeRole: "AXButton", title: "Go", enabled: true, focused: false, childCount: 0, actions: ["AXPress", "AXScrollToVisible"], x: 10, y: 20, width: 40, height: 20 }],
		["axNode", { ref: "e9", windowId: "7", role: "button", nativeRole: "AXButton", title: "Go", enabled: true, focused: false, childCount: 0, actions: ["AXPress", "AXScrollToVisible"], x: 10, y: 20, width: 40, height: 20 }],
		["axPerform", null, args => assert.equal(args.action, "AXScrollToVisible")],
		["axNode", { ref: "e9", windowId: "7", role: "button", nativeRole: "AXButton", title: "Go", enabled: true, focused: false, childCount: 0, actions: ["AXPress", "AXScrollToVisible"], x: 10, y: 20, width: 40, height: 20 }],
		["quitApplication", true, args => assert.deepEqual(args, { id: "Notes", force: false })],
		["openUrl", null, args => assert.equal(args.url, "https://example.com")],
		["clipboardReadImage", { data: "AQID", width: 64, height: 48 }],
		["capture", frame],
		["retire", undefined],
		["capabilities", {}],
	]) {
		const req = await receive();
		assert.equal(req.method, method);
		if (check) check(req.args);
		reply(req, value);
	}
	const stdRes = await receive();
	assert.equal(stdRes.ok, true, stdRes.error?.message);
	assert.deepEqual(stdRes.payload.returnValue, {
		pos: { x: 120, y: 340 },
		hitCount: 1,
		hitCx: 50,
		scrollMethod: "ax",
		quitOk: true,
		clipImgW: 64,
	});
});
