/** Options shared by every native input helper. */
interface ComputerInputOptions {
	/** Omit for background input, or foreground takeover while control is acquired. Explicit false always stays background. */
	takeover?: boolean;
}

/** Options for pointer clicks. */
interface ComputerClickOptions extends ComputerInputOptions {
	button?: "left" | "right" | "middle";
	count?: number;
	modifiers?: string[];
}

/** Options for pointer drags. */
interface ComputerDragOptions extends ComputerInputOptions {
	modifiers?: string[];
	keys?: string[];
}

/** Bounded key/button ownership, always released before the helper returns. */
interface ComputerHoldOptions extends ComputerInputOptions {
	/** Seconds, from 0 through 100. Held input is released even on cancellation. */
	duration: number;
}

/** Mouse hold with optional accompanying keys; no pressed state escapes the call. */
interface ComputerHoldMouseOptions extends ComputerHoldOptions {
	button?: "left" | "right" | "middle";
	keys?: string[];
}

/** Native installed application identity and observable running-process information. */
interface ComputerApplication {
	id: string;
	name: string;
	path: string;
	running: boolean;
	pid?: number;
}

/** Filters installed applications by identity/name/path or running state. */
interface ComputerApplicationQuery {
	query?: string;
	runningOnly?: boolean;
}

/** A native menu item snapshot; selection revalidates the command before dispatch. */
interface ComputerMenuItem {
	title: string;
	path: string[];
	enabled: boolean;
	checked: boolean;
	hasSubmenu: boolean;
	shortcut?: string;
}

/** A full screenshot paired with its window's accessibility snapshot. */
interface ComputerObservationResult extends ComputerScreenshotResult {
	ax: string;
	nodeCount: number;
	truncated: boolean;
}

/** Options for wheel scrolling; `dx`/`dy` are scroll units at the pointer position. */
interface ComputerScrollOptions extends ComputerInputOptions {
	dx?: number;
	dy?: number;
}

/** Options for capturing a screenshot; `silent` skips the auto-displayed image. */
interface ComputerScreenshotOptions {
	silent?: boolean;
}

/** Options for an accessibility-tree snapshot. */
interface ComputerAxOptions {
	/** Include nodes that are normally pruned as non-interactive. */
	all?: boolean;
	maxDepth?: number;
	maxNodes?: number;
}

interface ComputerAxNode {
	ref: string;
	role: string;
	nativeRole: string;
	title: string | null;
	description: string | null;
	value: string | null;
	actions: string[] | null;
	enabled: boolean;
	focused: boolean;
	selected: boolean | null;
	x: number | null;
	y: number | null;
	width: number | null;
	height: number | null;
	childCount: number;
}

interface ComputerAxSnapshot {
	text: string;
	nodeCount: number;
	truncated: boolean;
	skipped: number;
	nodes: Array<ComputerAxNode & { depth: number; parentRef: string | null }>;
	pageState: { status: "unknown" | "crashed" | "error"; evidence: string[] };
}

interface ComputerActivationExpectation {
	windowTitleContains?: string;
	elementQuery?: Omit<ComputerAxQuery, "limit">;
	elementValueEquals?: string;
	elementFocused?: boolean;
	selected?: boolean;
	timeoutMs?: number;
}

/** Accessibility query matched against role, title, and value. */
interface ComputerAxQuery {
	role?: string;
	title?: string;
	value?: string;
	limit?: number;
}

/** Window filter: exact `id` (a number means the same id as its string), or case-insensitive substrings of the owning app name and title. */
interface ComputerWindowFilter {
	id?: string | number;
	pid?: number;
	focused?: boolean;
	app?: string;
	title?: string;
}

/** Rectangle in platform-native global coordinates: physical desktop pixels on Windows, logical points on macOS. */
interface ComputerBounds {
	x: number;
	y: number;
	width: number;
	height: number;
}

/** One capturable top-level window in global desktop coordinates. */
interface ComputerWindowInfo extends ComputerBounds {
	/** Opaque backend-defined id; never parse it. */
	id: string;
	app: string;
	title: string;
	pid?: number;
	focused: boolean;
}

/** Monitor geometry in both desktop coordinates and composite screenshot pixels. */
interface ComputerDisplay extends ComputerBounds {
	id: string;
	name: string;
	/** OS DPI scale; screenshot mapping uses the explicit desktop and pixel rectangles. */
	scale: number;
	pixelX: number;
	pixelY: number;
	pixelWidth: number;
	pixelHeight: number;
	isPrimary: boolean;
}

/** Target-local region in pixels of the most recent full screenshot of the same target. */
interface CaptureRegion {
	x: number;
	y: number;
	width: number;
	height: number;
}

/** Saved screenshot frame; `width`/`height` are the emitted image size. */
interface ComputerScreenshotResult {
	path: string;
	/** Target ID for this frame: a window ID, `desktop`, or a `display:…` selector. */
	target: string;
	width: number;
	height: number;
	/** Full screenshot dimensions used by subsequent input, unchanged by zoom. */
	coordinateWidth: number;
	coordinateHeight: number;
	/** Captured rectangle in the full screenshot coordinate frame; absent for full screenshots. */
	region?: CaptureRegion;
}

type ComputerPoint = { x: number; y: number; target?: string } | ComputerLocateResult;
type ComputerHelpTopic = "window" | "browser" | "ax" | "pointer";
interface ComputerBrowserCapabilities {
	accessibility: boolean;
	tabs: string;
	urlFilter: string;
	javascriptExecution: false;
	domAccess: false;
}

/** Point from `locate`, in pixels of the silent full screenshot it captured (now the input frame). */
interface ComputerLocateResult {
	x: number;
	y: number;
	/** Size of the screenshot the point refers to. */
	width: number;
	height: number;
	target: string;
	/** Grounding model that answered. */
	model: string;
}

/** Native desktop backend and permission state. */
interface ComputerCapabilities {
	browser?: ComputerBrowserCapabilities;
	help?: string;
	/** Active native backend identifier. */
	backend: string;
	/** Linux display-server kind when applicable. */
	displayServer?: string;
	capture: boolean;
	input: boolean;
	/** Whether OS accessibility automation is available. */
	ax: boolean;
	/** Whether input can target a background window. */
	backgroundWindowInput: boolean;
	/** Whether window input accepts `takeover: true`. */
	takeover: boolean;
	/** Whether pressing Escape anywhere can revoke native control. Otherwise use the host interrupt. */
	globalEscape: boolean;
	capturePermission: string;
	inputPermission: string;
	axPermission: string;
	displayCount: number;
	applications: boolean;
	menus: boolean;
	heldInput: boolean;
	spaces: boolean;
}

/** Live accessibility element resolved from a snapshot ref; expired refs throw `StaleRef`. */
interface ComputerElement {
	/** Snapshot ref tag, e.g. `e5`. */
	readonly ref: string;
	readonly role: string;
	readonly nativeRole: string;
	readonly title?: string;
	readonly description?: string;
	readonly enabled: boolean;
	readonly focused: boolean;
	readonly childCount: number;
	readonly selected: boolean | null;
	value(): Promise<string | undefined>;
	setValue(value: string): Promise<void>;
	/** Bounds in global desktop coordinates, or null when the element has none. */
	bounds(): Promise<ComputerBounds | null>;
	attributes(): Promise<Record<string, string>>;
	actions(): Promise<string[]>;
	perform(action: string): Promise<void>;
	/** Perform the element's native press action; needs no screenshot. */
	press(): Promise<void>;
	activate(): Promise<{ outcome: "dispatched"; inputSent: true }>;
	activate(options: { expect: ComputerActivationExpectation; fallback?: "click" }): Promise<ComputerVerifiedActionResult>;
	/** Click the element's center with native input. */
	click(options?: ComputerInputOptions): Promise<void>;
	focus(): Promise<void>;
	parent(): Promise<ComputerElement | null>;
	children(): Promise<ComputerElement[]>;
}

/** Native input helpers shared by the desktop root and window handles; `x`/`y` are pixels in the most recent full screenshot of the same target, never zoom pixels. */
interface ComputerInputTarget {
	screenshot(options?: ComputerScreenshotOptions): Promise<ComputerScreenshotResult>;
	/** Display a detailed region without replacing the input frame. Use base full screenshot coordinates for subsequent input, not zoom pixels. */
	zoom(region: CaptureRegion, options?: ComputerScreenshotOptions): Promise<ComputerScreenshotResult>;
	/** Ask the `grounding` model where a described element is; captures a silent full screenshot (the new input frame) and never clicks. */
	locate(description: string): Promise<ComputerLocateResult>;
	click(x: number, y: number, options?: ComputerClickOptions): Promise<void>;
	click(point: ComputerPoint, options?: ComputerClickOptions): Promise<void>;
	doubleClick(x: number, y: number, options?: Omit<ComputerClickOptions, "count">): Promise<void>;
	doubleClick(point: ComputerPoint, options?: Omit<ComputerClickOptions, "count">): Promise<void>;
	move(x: number, y: number): Promise<void>;
	move(point: ComputerPoint): Promise<void>;
	drag(points: Array<[number, number] | ComputerPoint>, options?: ComputerDragOptions): Promise<void>;
	scroll(x: number, y: number, options?: ComputerScrollOptions): Promise<void>;
	scroll(point: ComputerPoint, options?: ComputerScrollOptions): Promise<void>;
	type(text: string, options?: ComputerInputOptions): Promise<void>;
	/** Key chord such as `"cmd+shift+p"` or `["cmd", "shift", "p"]`. */
	press(chord: string | string[], options?: ComputerInputOptions): Promise<void>;
	/** Hold keys for a bounded duration; release on completion, error, or cancellation. */
	holdKeys(keys: string[], options: ComputerHoldOptions): Promise<void>;
	/** Hold a mouse button at full-screenshot coordinates, then release it and any keys. */
	holdMouse(x: number, y: number, options: ComputerHoldMouseOptions): Promise<void>;
	holdMouse(point: ComputerPoint, options: ComputerHoldMouseOptions): Promise<void>;
}

/** Live display selector with an independent full-screenshot coordinate frame. */
interface ComputerDisplayTarget extends ComputerInputTarget {
	readonly id: string;
}

/** Window handle resolved by `window`/`focusedWindow`; identity fields are a snapshot taken at resolution. */
interface ComputerWindow extends ComputerInputTarget {
	readonly id: string;
	readonly binding: string | null;
	readonly app: string;
	readonly title: string;
	readonly pid?: number;
	readonly bounds: ComputerBounds;
	readonly focused: boolean;
	raise(): Promise<void>;
	/** Move this macOS window to the current Space without switching Spaces; recapture afterward. */
	bringToCurrentSpace(): Promise<void>;
	/** Emit one full screenshot and AX snapshot without exposing a partial failed observation. */
	observe(options?: ComputerScreenshotOptions & ComputerAxOptions): Promise<ComputerObservationResult>;
	readonly menu: {
		/** Inspect a menu path without activating the application. */
		items(path?: string | string[]): Promise<ComputerMenuItem[]>;
		/** Select one enabled command in this exact window. Omission follows task control; false stays background. */
		select(path: string[], options?: ComputerInputOptions): Promise<void>;
	};
	readonly act: {
		/** 1–4 query-based actions under confirmed control; returns through the first non-verified step. */
		sequence(steps: ComputerSequenceStep[]): Promise<ComputerVerifiedActionResult[]>;
		/** Verified press with explicit precondition and postcondition; returns verified, not_applied, or unknown. */
		press(options: Record<string, unknown>): Promise<ComputerVerifiedActionResult>;
		/** Verified fill with live value read-back; returns verified, not_applied, or unknown. */
		fill(options: Record<string, unknown>): Promise<ComputerVerifiedActionResult>;
		/** Verified save/export with duplicate-export guard and disk/PDF verification. */
		saveExport(options: Record<string, unknown>): Promise<ComputerVerifiedActionResult>;
	};
	/** Formatted accessibility tree as one string, one node per line with `[ref=eN]` tags. */
	ax(options?: ComputerAxOptions & { format?: "text" }): Promise<string>;
	ax(options: ComputerAxOptions & { format: "json" }): Promise<ComputerAxSnapshot>;
	axQuery(query?: ComputerAxQuery): Promise<ComputerAxNode[]>;
	find(query: ComputerAxQuery): Promise<ComputerElement[]>;
	ref(ref: string): Promise<ComputerElement>;
}

/** Desktop helpers shared by the direct `computer` facade and the `desktop` object inside `computer.run`. */
interface ComputerDesktop extends ComputerInputTarget {
	help(): Record<ComputerHelpTopic, string[]> | Promise<Record<ComputerHelpTopic, string[]>>;
	help(topic: ComputerHelpTopic): string[] | Promise<string[]>;
	readonly browser: {
		capabilities(): Promise<ComputerBrowserCapabilities>;
		tabs(options: { app: string; windowId?: string | number; titleContains?: string; urlContains?: string }): Promise<{
			tabs: Array<Pick<ComputerAxNode, "ref" | "title" | "enabled" | "selected" | "value"> & { windowId: string }>;
			issues: Array<{ code: string; windowId?: string; scope?: string }>;
		}>;
	};
	displays(): Promise<ComputerDisplay[]>;
	/** Select a display ID, "active", or "all" without changing configuration or resetting the worker. */
	display(selector: string): Promise<ComputerDisplayTarget>;
	readonly apps: {
		/** Discover native application identities without requiring capture permission. */
		list(options?: ComputerApplicationQuery): Promise<ComputerApplication[]>;
		/** Launch an exact identity/path or unique name; deliberate activation is opt-in. */
		open(idOrNameOrNativeAppPath: string, options?: { activate?: boolean }): Promise<ComputerApplication>;
	};
	readonly control: {
		/** Requires a live human UI confirmation; headless/refused requests never acquire. */
		acquire(options: { reason: string }): Promise<{ active: boolean }>;
		/** Revoke foreground permission and release native task ownership. */
		release(): Promise<void>;
		/** Read the live native ownership state, including revocation by interruption. */
		state(): Promise<{ active: boolean }>;
	};
	/** Fresh listing of handles with snapshot geometry. macOS lists at most 48 on-screen, shareable windows. */
	windows(filter?: ComputerWindowFilter): Promise<(ComputerWindow & ComputerWindowInfo)[]>;
	/** Filters resolve from a fresh bounded enumeration; explicit IDs use targeted native lookup, bypassing the macOS listing cap but preserving on-screen/shareability and permission checks. Candidates may disappear before the next call. */
	window(selector: string | number | ComputerWindowFilter | { binding: string }): Promise<ComputerWindow>;
	focusedWindow(): Promise<ComputerWindow | null>;
	/** Element under a global desktop coordinate. */
	elementAt(x: number, y: number): Promise<ComputerElement | null>;
	elementAt(point: ComputerPoint): Promise<ComputerElement | null>;
	focusedElement(): Promise<ComputerElement | null>;
	ref(ref: string): Promise<ComputerElement>;
	readonly clipboard: {
		read(): Promise<string>;
		write(text: string): Promise<void>;
	};
	readonly task: {
		start(taskId: string, goal: string): Promise<ComputerTaskRecord>;
		get(taskId: string): Promise<ComputerTaskRecord | null>;
		list(): Promise<ComputerTaskRecord[]>;
		recordStep(taskId: string, step: Record<string, unknown>): Promise<ComputerTaskRecord>;
		block(req: Record<string, unknown>): Promise<ComputerTaskRecord>;
		resume(taskId: string, answer: string): Promise<ComputerTaskRecord>;
		complete(taskId: string, evidence?: unknown): Promise<ComputerTaskRecord>;
	};
}

type ComputerSequenceStep = { elementQuery: Omit<ComputerAxQuery, "limit"> } & (
	| { action: "fill"; value: string }
	| { action: "press"; expect: { elementQuery: Omit<ComputerAxQuery, "limit">; elementValueEquals?: string } }
);

/** Result of a verified desktop action (`press`, `fill`, or `saveExport`). */
interface ComputerVerifiedActionResult {
	outcome: "verified" | "not_applied" | "unknown";
	action: string;
	reason: string;
	staleReason?: string;
	inputSent: boolean;
	preconditionEvidence?: unknown;
	postconditionEvidence?: unknown;
	recoveryHint?: string;
}

/** Session-scoped task record for recovery across modals, app switches, and handoffs. */
interface ComputerTaskRecord {
	taskId: string;
	goal: string;
	status: "in_progress" | "blocked" | "completed" | "failed";
	steps: Array<{
		stepId: string;
		description: string;
		outcome: "verified" | "not_applied" | "unknown";
		inputSent: boolean;
		evidence?: unknown;
		timestampMs: number;
	}>;
	blocker?: {
		stepId: string;
		kind: string;
		completedSummary: string[];
		question: string;
		options: string[];
		resumeHint: string;
		formattedMessage: string;
	};
	resolutions?: Array<{ stepId: string; answer: string; timestampMs: number }>;
	completionEvidence?: unknown;
}

/** Scope object passed as the first argument to a computer run function. */
interface ComputerRunScope {
	/** Persistent host-desktop facade; `capabilities()` is also available here. */
	readonly desktop: ComputerDesktop & { capabilities(): Promise<ComputerCapabilities | undefined> };
	/** Sleep for milliseconds or poll a predicate until truthy. */
	readonly wait: (
		msOrPredicate: number | (() => unknown),
		options?: {
			/** Maximum polling time in milliseconds. */
			timeout?: number;
			/** Delay between predicate calls in milliseconds. */
			interval?: number;
		},
	) => Promise<unknown>;
	/** Throw with `message` when `condition` is falsy. */
	readonly assert: (condition: unknown, message?: string) => void;
}

/** Arguments and policy for code executed by `computer.run`. */
interface ComputerRunOptions {
	/** Positional arguments passed after the run-scope object. */
	args?: unknown[];
	/** Allow desktop inspection while blocking desktop-facade input and mutation. */
	read_only?: boolean;
	/** Execution timeout in seconds. */
	timeout?: number;
}

/** Session-scoped host-computer facade available in JavaScript Eval. Direct helpers each run one approved call. */
declare const computer: ComputerDesktop & {
	/** Run a serialized function in the persistent computer runtime for multi-step sequences. */
	run<R>(
		fn: (scope: ComputerRunScope, ...args: unknown[]) => R | Promise<R>,
		options?: ComputerRunOptions,
	): Promise<Awaited<R>>;
	/** Run a JavaScript function body with desktop, wait, and assert globals, not Eval's computer global. */
	run<R = unknown>(code: string, options?: ComputerRunOptions): Promise<R>;
	/** Return native backend capabilities and permission state. */
	capabilities(): Promise<ComputerCapabilities | undefined>;
	/** End the persistent desktop session; later calls fail. */
	close(): Promise<void>;
};
