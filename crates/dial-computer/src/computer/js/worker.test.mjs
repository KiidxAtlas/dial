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
