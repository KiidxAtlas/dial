{
	const validateOptions = (label, options) => {
		if (options === undefined) return {};
		if (options === null || typeof options !== "object" || Array.isArray(options)) {
			throw new TypeError(`${label}() expects an options object`);
		}
		return options;
	};
	const serializeFunction = (label, fn) => {
		const source = String(fn);
		if (source.includes("[native code]")) {
			throw new TypeError(
				`${label} cannot serialize a native or bound function; pass an arrow or function expression`,
			);
		}
		return source;
	};
	const encodeArg = (label, value) => {
		if (typeof value === "function") return { __dial_fn: serializeFunction(label, value) };
		if (value instanceof RegExp) return { __dial_re: { source: value.source, flags: value.flags } };
		return value;
	};
	const encodeArgs = (label, args) => {
		const trimmed = [...args];
		while (trimmed.length > 0 && trimmed[trimmed.length - 1] === undefined) trimmed.pop();
		return trimmed.map(value => encodeArg(label, value));
	};
	const invoke = async (action, options) => {
		const response = await globalThis.__dial_prelude__("computer", { ...options, action });
		if (!response || typeof response !== "object" || Array.isArray(response)) {
			throw new TypeError("computer returned an invalid response");
		}
		if (typeof response.text === "string" && response.text.length > 0) {
			globalThis.__dial_display__(response.text);
		}
		// __dial_prelude__ returns raw ToolOutput.data, not a tool-result envelope.
		return response;
	};
	const callValue = async chain => {
		const details = await invoke("call", { chain });
		return details.value;
	};
	const step = (method, args) => ({ method, args: encodeArgs("computer helper argument", args) });
	// Methods stay non-enumerable so handles display and serialize as their identity fields only.
	const defineMethod = (target, name, fn) => Object.defineProperty(target, name, { value: fn });
	const defineValueMethods = (target, methods, chain) => {
		for (const method of methods) {
			defineMethod(target, method, (...args) => callValue(chain(step(method, args))));
			if (method === "screenshot") defineMethod(target, "capture", target.screenshot);
		}
	};

	const windowFields = ["id", "binding", "app", "title", "pid", "bounds", "focused", "x", "y", "width", "height"];
	const windowValueMethods = [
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
		"raise",
		"ax",
		"axQuery",
		"observe",
		"holdKeys",
		"holdMouse",
		"bringToCurrentSpace",
	];
	const elementFields = ["ref", "role", "nativeRole", "title", "description", "enabled", "focused", "selected", "childCount"];
	const elementValueMethods = [
		"value",
		"setValue",
		"bounds",
		"attributes",
		"actions",
		"perform",
		"activate",
		"press",
		"click",
		"focus",
	];
	const desktopValueMethods = [
		"holdKeys",
		"holdMouse",
		"displays",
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
	];

	const copyFields = (target, fields, snapshot) => {
		for (const field of fields) {
			if (snapshot[field] !== undefined)
				Object.defineProperty(target, field, { value: snapshot[field], enumerable: true });
		}
	};
	const makeElement = snapshot => {
		const element = {};
		copyFields(element, elementFields, snapshot);
		defineMethod(element, "toString", () => `<element ${snapshot.ref} ${snapshot.role}>`);
		const via = next => [step("ref", [snapshot.ref]), next];
		defineValueMethods(element, elementValueMethods, via);
		defineMethod(element, "parent", async () => {
			const parent = await callValue(via(step("parent", [])));
			return parent ? makeElement(parent) : null;
		});
		defineMethod(element, "children", async () => (await callValue(via(step("children", [])))).map(makeElement));
		return Object.freeze(element);
	};
	const resolveElement = async chain => {
		const snapshot = await callValue(chain);
		return snapshot ? makeElement(snapshot) : null;
	};
	const makeWindow = snapshot => {
		const win = {};
		copyFields(win, windowFields, snapshot);
		defineMethod(win, "toString", () => `<window ${snapshot.id} ${snapshot.app}>`);
		const via = next => [step("window", [snapshot.binding ? { binding: snapshot.binding } : snapshot.id]), next];
		defineValueMethods(win, windowValueMethods, via);
		for (const [namespace, methods] of [
			["menu", ["items", "select"]],
			["act", ["press", "fill", "background", "saveExport"]],
		]) {
			const nested = {};
			for (const method of methods)
				defineMethod(nested, method, (...args) => callValue(via(step(`${namespace}.${method}`, args))));
			defineMethod(win, namespace, Object.freeze(nested));
		}
		defineMethod(win, "find", async query => (await callValue(via(step("find", [query])))).map(makeElement));
		defineMethod(win, "findOne", async query => {
			const [first] = await win.find({ ...query, limit: 1 });
			if (!first) throw new Error(`findOne(${JSON.stringify(query ?? {})}) matched no element; inspect win.ax() for the actual roles and titles.`);
			return first;
		});
		defineMethod(win, "ref", ref => resolveElement([step("ref", [ref])]));
		return Object.freeze(win);
	};
	const resolveWindow = async chain => {
		const snapshot = await callValue(chain);
		return snapshot ? makeWindow(snapshot) : null;
	};

	const makeDisplay = snapshot => {
		const target = {};
		copyFields(target, ["id"], snapshot);
		const via = next => [step("display", [snapshot.id]), next];
		defineValueMethods(
			target,
			desktopValueMethods.filter(method => method !== "displays"),
			via,
		);
		return Object.freeze(target);
	};

	const computer = {};
	defineValueMethods(computer, desktopValueMethods, next => [next]);
	computer.help = topic => callValue([step("help", [topic])]);
	computer.display = async selector => makeDisplay(await callValue([step("display", [selector])]));
	for (const [namespace, methods] of [
		["apps", ["list", "open"]],
		["browser", ["capabilities", "tabs"]],
		["control", ["acquire", "release", "state"]],
		["task", ["start", "get", "list", "recordStep", "block", "resume", "complete"]],
	]) {
		const nested = {};
		for (const method of methods)
			defineMethod(nested, method, (...args) => callValue([step(`${namespace}.${method}`, args)]));
		computer[namespace] = Object.freeze(nested);
	}
	computer.windows = async filter => (await callValue([step("windows", [filter])])).map(makeWindow);
	computer.window = async selector => {
		// An undefined binding disappears in JSON, leaving an unguarded {} selector.
		if (selector && Object.hasOwn(selector, "binding") && !selector.binding) {
			throw new TypeError("Window binding unavailable; refresh windows() and verify the intended window.");
		}
		return await resolveWindow([step("window", [selector])]);
	};
	computer.focusedWindow = () => resolveWindow([step("focusedWindow", [])]);
	computer.elementAt = (x, y) => resolveElement([step("elementAt", [x, y])]);
	computer.focusedElement = () => resolveElement([step("focusedElement", [])]);
	computer.ref = ref => resolveElement([step("ref", [ref])]);
	computer.clipboard = Object.freeze({
		read: () => callValue([step("clipboard.read", [])]),
		write: text => callValue([step("clipboard.write", [text])]),
	});
	computer.run = async (fnOrCode, options) => {
		if (typeof fnOrCode !== "function" && typeof fnOrCode !== "string") {
			throw new TypeError("computer.run() expects a function or code string");
		}
		const opts = validateOptions("computer.run", options);
		const parameters = {};
		if (opts.read_only !== undefined) parameters.read_only = opts.read_only;
		if (opts.timeout !== undefined) parameters.timeout = opts.timeout;
		if (typeof fnOrCode === "function") {
			parameters.fn = serializeFunction("computer.run()", fnOrCode);
			parameters.args = encodeArgs("computer.run() argument", Array.isArray(opts.args) ? opts.args : []);
		} else {
			parameters.code = fnOrCode;
		}
		const details = await invoke("run", parameters);
		return details.value;
	};
	computer.capabilities = async () => {
		const details = await invoke("capabilities", {});
		return "backend" in details ? details : undefined;
	};
	computer.close = async () => {
		await invoke("close", {});
	};
	globalThis.computer = Object.freeze(computer);
}
