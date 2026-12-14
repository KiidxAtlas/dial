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
  const log = (level, args) => send({ kind: "log", level, text: Array.from(args, show).join(" ").slice(0, 2000) });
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
      for (const el of [root, ...root.querySelectorAll('[dial-field], [dial-done], [dial-remove]')]) {
        if (el.hasAttribute('dial-done')) {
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

  // Host input is data, never a function body. Actions stay inside this document.
  function interact({ action, selector, value }) {
    const el = document.querySelector(selector);
    if (!(el instanceof HTMLElement)) throw new Error("No matching HTML element");
    switch (action) {
      case "inspect": {
        const { x, y, width, height } = el.getBoundingClientRect();
        return { tag: el.localName, text: el.innerText.slice(0, 4000), x, y, width, height };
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

  addEventListener("message", (event) => {
    const message = event.data;
    if (event.source !== host || !message || message.dial !== 1) return;
    if (message.kind === "data") {
      dial.type = message.type;
      dial.items = message.items ?? [];
      dial.state = message.state ?? {};
      dial.images = message.images ?? {};
      dial.ready = true;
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

  send({ kind: "ready" });
  // After load, plus a moment for first paint. Not requestAnimationFrame: WebKit throttles it in
  // cross-origin frames the user has not interacted with yet.
  const loaded = () => setTimeout(() => send({ kind: "loaded" }), 120);
  if (document.readyState === "complete") loaded();
  else addEventListener("load", loaded);
})();
