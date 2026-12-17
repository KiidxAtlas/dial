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

test("invalid apps and pointer calls explain the signature before native dispatch", { timeout: 5000 }, async t => {
	const { receive, send, reply } = await startWorker(t);
	for (const [code, hint] of [
		["await desktop.apps()", /desktop\.apps\.list\(\)/],
		["await desktop.click({x: 1, y: 2})", /click\(point\.x, point\.y\)/],
		["await desktop.move(1, Infinity)", /two finite numbers/],
	]) {
		send({ type: "run", id: code, timeoutMs: 10000, session: { readOnly: false }, code });
		const cancel = await receive();
		assert.equal(cancel.method, "cancel", code);
		reply(cancel);
		assert.match((await receive()).error.message, hint);
	}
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
