// The `window.dial` runtime every Type app gets, injected before the app's own scripts by
// `types::custom_page`. The page runs in a sandboxed frame with an opaque origin: it talks to
// Dial Desktop (`AppFrame.vue`) only by `postMessage`, and the host checks every request.
(() => {
  if (window.dial) return;
  const host = window.parent;
  const send = (message) => host.postMessage(Object.assign({ dial: 1 }, message), "*");
  let seq = 0;
  const waiting = new Map();
  const listeners = new Set();
  const call = (op, args) =>
    new Promise((resolve, reject) => {
      const id = ++seq;
      waiting.set(id, { resolve, reject });
      send({ kind: "call", id, op, args });
    });

  const show = (value) => {
    if (value instanceof Error) return value.stack || `${value.name}: ${value.message}`;
    if (typeof value === "string") return value;
    if (value instanceof Element) return value.outerHTML.slice(0, 300);
    try {
      return JSON.stringify(value);
    } catch {
      return String(value);
    }
  };
  const diagnostics = { errors: 0, warnings: 0 };
  const log = (level, args) => {
    if (level === 'error') diagnostics.errors++;
    if (level === 'warn') diagnostics.warnings++;
    send({ kind: 'log', level, text: Array.from(args, show).join(' ').slice(0, 2000) });
  };
  for (const level of ["error", "warn", "info", "log"]) {
    const original = console[level];
    console[level] = function (...args) {
      log(level, args);
      return original.apply(this, args);
    };
  }
  addEventListener(
    "error",
    (event) => {
      const target = event.target;
      if (target && target !== window && (target.src || target.href)) {
        log("error", [`Failed to load ${target.tagName.toLowerCase()} ${target.src || target.href}`]);
      } else {
        log("error", [`${event.message}${event.lineno ? ` (line ${event.lineno}:${event.colno})` : ""}`, event.error ?? ""]);
      }
    },
    true,
  );
  addEventListener("unhandledrejection", (event) => log("error", ["Unhandled promise rejection:", event.reason]));

  const notify = () => {
    for (const listener of listeners) {
      try {
        listener(dial);
      } catch (error) {
        console.error(error);
      }
    }
  };

  const dial = {
    /** {id, name, description, icon, accent, fields} */
    type: null,
    items: [],
    state: {},
    images: {},
    /** "light" or "dark", as the app is shown now. */
    theme: null,
    ready: false,
    /** Call `listener(dial)` now (once data arrived) and whenever the type, items or state change. */
    onChange(listener) {
      listeners.add(listener);
      if (dial.ready) {
        try {
          listener(dial);
        } catch (error) {
          console.error(error);
        }
      }
      return () => listeners.delete(listener);
    },
    add: (fields) => call("add", { fields }),
    update: (itemId, changes = {}) => call("update", { itemId, fields: changes.fields, done: changes.done }),
    remove: (itemId) => call("remove", { itemId }),
    move: (itemId, to) => call("move", { itemId, to }),
    setState: (state) => {
      dial.state = state;
      return call("setState", { state });
    },
    /** A data: URL (or Blob/File) of a PNG, JPEG, GIF or WebP image → its asset name for an image field. */
    saveImage: async (image) => {
      const url = typeof image === "string" ? image : await new Promise((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(reader.result);
        reader.onerror = () => reject(reader.error);
        reader.readAsDataURL(image);
      });
      const name = await call("saveImage", { data: String(url).replace(/^data:[^,]*,/, "") });
      return name;
    },
    /** A data: URL for an image field's value, or null while it loads. */
    image(name) {
      if (typeof name !== 'string' || !Object.hasOwn(dial.images, name)) return null;
      const url = dial.images[name];
      if (typeof url !== 'string') return null;
      // Both built-in layouts and dial-field bindings use this as img.src. Only
      // reconstruct the raster data URLs emitted by the host, never arbitrary URLs.
      const match = /^data:image\/(png|jpeg|gif|webp);base64,([A-Za-z0-9+/]+={0,2})$/.exec(url);
      if (!match || match[2].length % 4 !== 0) return null;
      return `data:image/${match[1]};base64,${match[2]}`;
    },
    notify: (title, body = "") => call("notify", { title: String(title), body: String(body) }),
    /** Request a reviewed chat send. No chat contents are returned. */
    ask: (text) => call('ask', { text }),
    connect: (platform) => call('connect', { platform }),
    publish: ({ platform, account, text }) => call('publish', { platform, account, text }),
    schedule: (prompt) => call('schedule', { prompt }),
    // Keep generated text on a private channel, even if the iframe navigates mid-request.
    async generate(prompt, { signal, onDelta } = {}) {
      signal?.throwIfAborted();
      const { port1, port2 } = new MessageChannel();
      const cancel = () => port1.postMessage({ cancel: true });
      try {
        return await new Promise((resolve, reject) => {
          port1.onmessage = ({ data }) => {
            if (data.delta !== undefined) {
              try { onDelta?.(data.delta); } catch (error) { cancel(); reject(error); }
            } else if (data.cancelled || signal?.aborted) {
              reject(new DOMException('Generation cancelled', 'AbortError'));
            } else if (data.error) reject(new Error(data.error));
            else resolve(data.text);
          };
          host.postMessage({ dial: 1, kind: 'generate', prompt }, '*', [port2]);
          signal?.addEventListener('abort', cancel, { once: true });
        });
      } finally {
        signal?.removeEventListener('abort', cancel);
        port1.close();
      }
    },
    open: (url) => call("open", { url: String(url) }),
  };
  window.dial = dial;

  // Opt-in HTML bindings. Keep real DOM nodes across snapshots so edits retain focus.
  function bindPage() {
    const templates = [...document.querySelectorAll('template[dial-items]')];
    const settings = [...document.querySelectorAll('input[dial-state], textarea[dial-state], select[dial-state]')];
    const forms = [...document.querySelectorAll('form[dial-add]')];
    if (!templates.length && !settings.length && !forms.length) return;

    const pending = new WeakSet();
    const errors = new WeakMap();
    async function save(el, write, rollback) {
      if (pending.has(el)) return;
      pending.add(el);
      errors.get(el)?.remove();
      el.setAttribute('aria-busy', 'true');
      try {
        await write();
      } catch (error) {
        rollback?.();
        console.error(error);
        const message = document.createElement('span');
        message.setAttribute('role', 'alert');
        message.textContent = error.message;
        el.after(message);
        errors.set(el, message);
      } finally {
        pending.delete(el);
        el.removeAttribute('aria-busy');
      }
    }

    function bindControl(el, write) {
      const checkbox = el.type === 'checkbox';
      const read = () => checkbox ? el.checked : el.value;
      const initial = read();
      const display = value => {
        if (checkbox) el.checked = Boolean(value);
        else el.value = value ?? '';
      };
      let last = initial;
      el.addEventListener('change', () => {
        const value = read();
        el.disabled = true;
        save(el, () => write(value), () => display(last)).finally(() => { el.disabled = false; });
      });
      return value => {
        last = value ?? initial;
        if (el !== document.activeElement || checkbox || el.localName === 'select') display(last);
      };
    }

    for (const el of settings) {
      const key = el.getAttribute('dial-state');
      const refresh = bindControl(el, value => call('setStateKey', { key, value }));
      dial.onChange(({ state }) => refresh(Object.hasOwn(state, key) ? state[key] : undefined));
    }
    for (const form of forms) {
      form.addEventListener('submit', event => {
        event.preventDefault();
        const fields = Object.fromEntries(new FormData(form));
        save(form, async () => {
          await dial.add(fields);
          const current = Object.fromEntries(new FormData(form));
          if (JSON.stringify(current) === JSON.stringify(fields)) HTMLFormElement.prototype.reset.call(form);
        });
      });
    }

    function row(template, id) {
      const root = template.content.firstElementChild.cloneNode(true);
      const updates = [];
      for (const el of [root, ...root.querySelectorAll('[dial-field], [dial-done], [dial-remove], button[dial-set]')]) {
        if (el.matches('button[dial-set]')) {
          const key = el.getAttribute('dial-set');
          el.addEventListener('click', event => {
            event.preventDefault();
            save(el, () => {
              if (!key || !el.hasAttribute('value')) throw new Error('dial-set needs a field key and value');
              return dial.update(id, { fields: { [key]: el.value } });
            });
          });
          updates.push(item => el.setAttribute('aria-pressed', String(item.fields[key] === el.value)));
        } else if (el.hasAttribute('dial-done')) {
          const refresh = bindControl(el, done => dial.update(id, { done }));
          updates.push(item => refresh(item.done));
        } else if (el.hasAttribute('dial-remove')) {
          el.addEventListener('click', event => {
            event.preventDefault();
            save(el, () => dial.remove(id));
          });
        } else if (el.hasAttribute('dial-field')) {
          const key = el.getAttribute('dial-field');
          const refresh = el.matches('input, textarea, select')
            ? bindControl(el, value => dial.update(id, { fields: { [key]: value } }))
            : value => {
              if (el.localName === 'img') {
                const src = dial.image(value);
                if (src) el.src = src;
                else el.removeAttribute('src');
              } else el.textContent = Array.isArray(value) ? value.join(', ') : value ?? '';
            };
          updates.push(item => refresh(item.fields[key]));
        }
      }
      return { root, refresh: item => updates.forEach(update => update(item)) };
    }

    // In a fragment starting with a template, HTML parsing puts it in the head.
    // Move these anchors together so their generated rows are visible and ordered.
    document.body.prepend(...templates.filter(template => template.parentNode === document.head));
    for (const template of templates) {
      if (template.content.childElementCount !== 1) {
        console.error('Use one root element inside <template dial-items>');
        continue;
      }
      let rows = new Map();
      dial.onChange(({ items }) => {
        const next = new Map();
        for (const item of items) {
          const entry = rows.get(item.id) ?? row(template, item.id);
          entry.refresh(item);
          next.set(item.id, entry);
        }
        for (const [id, entry] of rows) if (!next.has(id)) entry.root.remove();
        let anchor = template;
        for (const { root } of next.values()) {
          if (anchor.nextSibling !== root) anchor.after(root);
          anchor = root;
        }
        rows = next;
      });
    }
  }
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', bindPage);
  else bindPage();

  // Links leave the sandbox through the host, in the user's browser.
  document.addEventListener("click", (event) => {
    const link = event.target instanceof Element && event.target.closest("a[href]");
    if (!link || event.defaultPrevented) return;
    const href = link.getAttribute("href") || "";
    if (/^(https?:|mailto:)/i.test(href)) {
      event.preventDefault();
      dial.open(link.href);
    }
  });

  // No focus, scroll or synthetic events in live or custom apps. Probe only visible controls,
  // capping layout reads even if an app has thousands of rows. A pointer hit is not a click.
  function inspectPage() {
    const root = document.scrollingElement ?? document.documentElement;
    const width = root.clientWidth || innerWidth;
    const height = root.clientHeight || innerHeight;
    const content = { width: root.scrollWidth, height: root.scrollHeight };
    const issues = [];
    if (!width || !height) issues.push('No visible viewport');
    if (content.width > width + 1) issues.push(`Horizontal overflow: ${content.width}px in ${width}px`);
    const modal = CSS.supports('selector(:modal)') && document.querySelector('dialog:modal');
    const scope = modal || document.body || document.documentElement;
    const candidates = scope.querySelectorAll('button, input, select, textarea, summary, a[href], [role=button], [role=tab]');
    let controls = 0, hits = 0, stops = 0;
    for (let i = 0; i < Math.min(candidates.length, 128); i++) {
      const el = candidates[i];
      if (el.matches(':disabled, [aria-disabled=true]') || el.closest('[inert]')) continue;
      const rect = el.getBoundingClientRect();
      const x = rect.left + rect.width / 2, y = rect.top + rect.height / 2;
      if (rect.width <= 1 || rect.height <= 1 || x < 0 || x >= width || y < 0 || y >= height) continue;
      const style = getComputedStyle(el);
      if (style.visibility !== 'visible' || style.opacity === '0') continue;
      controls++;
      if (el.tabIndex >= 0) stops++;
      const hit = document.elementFromPoint(x, y);
      if (el.contains(hit) || (hit?.closest('label')?.control === el)) hits++;
      else if (issues.length < 8) {
        const target = el.id ? `#${el.id.slice(0, 60)}` : `${el.localName} at ${Math.round(x)},${Math.round(y)}`;
        issues.push(`Pointer cannot reach center of ${target}`);
      }
    }
    if (controls && !stops) issues.push('No visible controls in the tab order');
    if (!controls && !scope.innerText.trim() && !scope.querySelector('img, svg, canvas, video, audio')) {
      issues.push('No visible text, controls or media detected');
    }
    const exercised = [`Pointer hit tests: ${hits}/${controls}`, `Tab stops: ${stops}/${controls}`];
    if (searchCheck) {
      exercised.push('Built-in preview: search and restore');
      if (searchCheck.issue) issues.push(searchCheck.issue);
    }
    return { viewport: { width, height }, content, controls, issues, exercised, console: { ...diagnostics } };
  }

  // Only the host can designate a disposable built-in. A custom app with identical markup
  // may run arbitrary code on input, so never infer permission from a selector or a URL.
  let searchCheck;
  function exerciseSearch() {
    const search = document.querySelector('input[type=search]');
    const empty = document.getElementById('empty');
    if (searchCheck || !dial.items.length || !search || search.value || !empty?.hidden || document.querySelector('#reader:not([hidden])')) return;
    const set = value => {
      search.value = value;
      search.dispatchEvent(new Event('input', { bubbles: true }));
    };
    searchCheck = {};
    try {
      set('__dial_preview_unmatched_9bcacb28__');
      if (empty.hidden) searchCheck.issue = 'Search did not show an empty result';
    } finally {
      set('');
      if (!empty.hidden) searchCheck.issue = 'Clearing search did not restore results';
    }
  }

  // Host input is data, never a function body. Actions stay inside this document.
  function interact({ action, selector, value }) {
    const el = document.querySelector(selector);
    if (!(el instanceof HTMLElement)) throw new Error("No matching HTML element");
    switch (action) {
      case "inspect": {
        const { x, y, width, height } = el.getBoundingClientRect();
        return { tag: el.localName, text: el.innerText.slice(0, 4000), x, y, width, height, checks: inspectPage() };
      }
      case "click": el.click(); return null;
      case "fill":
        if (!(el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) || typeof value !== "string") {
          throw new Error("fill requires an input or textarea and a string value");
        }
        el.value = value;
        el.dispatchEvent(new Event("input", { bubbles: true }));
        el.dispatchEvent(new Event("change", { bubbles: true }));
        return null;
      default: throw new Error("Unknown Type action");
    }
  }

  // `--dial-*` follow the app's theme; a page that does not use them is unaffected.
  const applyTheme = (theme) => {
    if (!theme) return;
    dial.theme = theme.scheme;
    const root = document.documentElement;
    root.dataset.dialTheme = theme.scheme;
    for (const [name, value] of Object.entries(theme.values ?? {})) {
      if (value) root.style.setProperty(`--dial-${name}`, value);
    }
  };

  addEventListener("message", (event) => {
    const message = event.data;
    if (event.source !== host || !message || message.dial !== 1) return;
    if (message.kind === "data") {
      dial.type = message.type;
      dial.items = message.items ?? [];
      dial.state = message.state ?? {};
      dial.images = message.images ?? {};
      applyTheme(message.theme);
      dial.ready = true;
      notify();
      scheduleChecks(message.revision, message.preview === true && message.builtIn === true);
    } else if (message.kind === "theme") {
      applyTheme(message.theme);
      notify();
    } else if (message.kind === "reply") {
      const pending = waiting.get(message.id);
      if (!pending) return;
      waiting.delete(message.id);
      if (message.ok) pending.resolve(message.value);
      else pending.reject(new Error(message.error));
    } else if (message.kind === "interact") {
      try {
        send({ kind: "interaction-result", id: message.id, ok: true, value: interact(message.operation) });
      } catch (error) {
        send({ kind: "interaction-result", id: message.id, ok: false, error: error instanceof Error ? error.message : show(error) });
      }
    }
  });

  // Wait for both the app and its data (images may arrive after load), then allow first paint.
  // WebKit throttles animation frames in cross-origin frames without user interaction.
  let loaded = document.readyState === 'complete';
  let timer, revision, builtInPreview;
  function scheduleChecks(nextRevision, exercise) {
    revision = nextRevision;
    builtInPreview = exercise;
    if (!loaded || !dial.ready) return;
    clearTimeout(timer);
    timer = setTimeout(() => {
      let checks;
      try {
        if (builtInPreview) exerciseSearch();
        checks = inspectPage();
        for (const issue of checks.issues) send({ kind: 'log', level: 'warn', text: `Type check: ${issue}` });
      } catch (error) {
        log('error', ['Type checks failed:', error]);
      }
      send({ kind: 'loaded', revision, checks });
    }, 120);
  }
  if (!loaded) addEventListener('load', () => {
    loaded = true;
    scheduleChecks(revision, builtInPreview);
  }, { once: true });
  send({ kind: 'ready' });
})();
