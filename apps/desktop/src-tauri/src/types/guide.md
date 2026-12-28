# Building a Type's app

For saved items, **send fields, not code**. Example `types_create` (for an existing blank Type,
put the same fields and layout in `types_update` → `changes`):

```json
{"name":"Recipes","layout":"cookbook","fields":[{"key":"title"},{"key":"ingredients","kind":"list"},{"key":"method","kind":"steps"}]}
```

Dial supplies search, forms, editing and storage. The first text field is the heading.
`collection` is the default; `tracker` adds completion and progress; `cookbook` treats lists
as ingredient checklists (checks last until reload) and steps as numbered instructions.
Keep field keys stable. Save supplied items with `types_add_item`. No HTML or build loop needed.

Plan around what the user will do next. A growth plan is a tracker of separate leads, tasks,
experiments and dated observations, not one item with a list embedded in prose. Use `title`,
`kind`, `status`, `related` (tags matching other titles), `url`, `date`, numeric `value`, `unit`
and Markdown `notes` as appropriate. Reuse the same metric title and unit across dates. Keep
evidence and drafts separate from outcomes. Update by item ID; append new measurements rather
than replacing the baseline. Don't change an existing schema just to save an item.

## Interactive apps and websites

Implement the requested behavior, not a screenshot of it. Use JavaScript for calculations,
navigation, timers and local interactions. Use the item API for records, state for preferences,
and public HTTPS APIs for live data. Show failures and distinguish queued work from results.
Never put credentials in app code or state. If a service requires a backend, explain that limit.

Inside `template dial-items`, `<button dial-set="status" value="Ready">Mark ready</button>`
updates just that item's text field and reflects its saved value with `aria-pressed`.
For work that actually needs an agent, call `dial.ask` from a user action:

```html
<button id="research">Ask Dial to research leads</button><output role="status"></output>
<script>
document.querySelector('#research').onclick = async function () {
  this.disabled = true;
  const status = document.querySelector('output');
  try {
    const sent = await dial.ask('Find three new leads with evidence and add them to this Type.');
    status.textContent = sent ? 'Sent to Type chat' : 'Cancelled';
  } catch (error) { status.textContent = error.message; }
  finally { this.disabled = false; }
};
</script>
```

The focused live app can propose up to 4,000 characters while Dial is idle. Desktop shows the
request for review every time. `true` means sent, not finished; `false` means declined. No chat
contents are returned. Render saved results via `dial.onChange`. Never auto-request on load.
Test the resulting state or output, not just the click. Don't send real requests during testing.

Other reviewed actions (live, focused app only; one request at a time):

- `await dial.generate(prompt, {signal, onDelta})` returns generated text, not a chat reply. Options are optional. Use an AbortController; handle AbortError on cancellation or decline. Send only the necessary plain text (up to 4,000 characters). Render as text, never executable markup. Validate any requested JSON before use.
- `await dial.connect(platform)` asks to open X, LinkedIn or Bluesky in Dial’s Browser. True means opened, not authenticated. Never ask for passwords or tokens.
- `await dial.publish({platform, account, text})` proposes one public post via the Type chat. Use an exact handle or profile slug and up to 3,000 characters (platform limits still apply). True means requested, **not posted**. Never retry automatically.
- `await dial.schedule(prompt)` proposes a recurring project prompt for review in Routines. True means editor requested, **not saved**. Do not assume a background run can access the Type or a signed-in browser.

For specialized experiences, supply `html` instead of `layout`. It replaces the built-in view,
not the items. Dial handles loading, rendering, updates and persistence for these attributes:

```html
<label>Reading goal <input dial-state="goal"></label>
<form dial-add><input name="title" required aria-label="Book"><button>Add</button></form>
<template dial-items>
  <article>
    <label>Read <input type="checkbox" dial-done></label>
    <input dial-field="title" aria-label="Title">
    <button dial-remove>Remove</button>
  </article>
</template>
```

- Use one root per template. `dial-field` on a span displays text, on an img loads an asset,
  and on a text control edits the field. `dial-done` saves completion; `dial-remove` deletes.
- `form dial-add` submits named text fields. Match names to saved keys.
- Outside the template, `dial-state` remembers a text input, textarea, single select or checkbox
  by key in the app's state object. Controls save on change, as strings or checkbox booleans.
- For custom interactions use the `window.dial` API below instead of duplicating a binding.

## How it runs

The app is one HTML document (`html`, up to 1 MB) shown in a sandboxed frame that fills the Type's
canvas (about 700-1400 px wide, full height; it must also work at 360 px). It has an opaque
origin: `localStorage`, cookies, IndexedDB, `alert`, `confirm`, `prompt`, popups and top-level
navigation are unavailable. Build dialogs and confirmations into the page.

Network is https only: `fetch` works with APIs that allow CORS (weather without a key:
`https://api.open-meteo.com/v1/forecast` and `https://geocoding-api.open-meteo.com/v1/search`),
and scripts, styles, fonts and images may load from https CDNs (`https://cdn.jsdelivr.net`,
`https://esm.sh`, `https://fonts.googleapis.com`). Plain JS or ES modules from a CDN; no build
step. Never embed API keys. Handle offline and failed requests with a
clear message and a retry.

## Libraries

Use a library whenever it makes the app better than hand-written DOM code would: 3D, maps,
charts, physics, audio, animation, drag and drop, a component framework for a large UI. Load it
from a CDN as an ES module (an import map keeps imports short) or a classic script:

```html
<script type="importmap">{"imports": {
  "three": "https://cdn.jsdelivr.net/npm/three@0.170.0/build/three.module.js",
  "three/addons/": "https://cdn.jsdelivr.net/npm/three@0.170.0/examples/jsm/",
  "vue": "https://cdn.jsdelivr.net/npm/vue@3.5/dist/vue.esm-browser.prod.js"
}}</script>
<script type="module">
  import * as THREE from "three";
  import { OrbitControls } from "three/addons/controls/OrbitControls.js";
</script>
```

Known to work this way (`https://cdn.jsdelivr.net/npm/<package>@<major>/+esm` loads most npm
packages as a module; `https://esm.sh/<package>` is the alternative):
- 3D and games: `three` (with `three/addons/` for controls, loaders, post-processing), `pixi.js@8`,
  `phaser@3` (classic script `dist/phaser.min.js`), `matter-js` or `@dimforge/rapier2d-compat` for
  physics, `canvas-confetti`.
- UI frameworks: `vue@3` (the `vue.esm-browser` build compiles templates in the page, so
  `createApp({ template: ... })` and components as objects work without a build), `petite-vue`,
  `alpinejs@3` (classic script `dist/cdn.min.js`, `defer`), Preact with `htm`
  (`https://esm.sh/htm/preact/standalone`), `@tailwindcss/browser@4` (classic script) for
  utility CSS.
- Data and maps: `chart.js@4`, `d3@7`, `echarts@5`, `leaflet@1.9` (script `dist/leaflet.js` plus
  `dist/leaflet.css`; OpenStreetMap tiles from `https://tile.openstreetmap.org/{z}/{x}/{y}.png`),
  `maplibre-gl@4`.
- Motion and sound: `gsap@3`, `motion@11`, `tone@15` (start audio from a click), `howler@2`.
- Content and interaction: `marked` + `dompurify` for markdown, `sortablejs` for drag-to-reorder,
  `dayjs`, `fuse.js` for fuzzy search, `lucide` icons, Google Fonts.

Frameworks that need a build step or a server (Nuxt, Next, SvelteKit, Vite, Angular, `.vue` or
`.jsx` files) cannot run here: build the same thing with Vue, Preact + htm or Alpine from the CDN,
with hash-based views (`#/recipe/abc`) instead of a router. Pin the major version, keep to a few
libraries that each earn their place, and check the console errors in `types_screenshot`: a
wrong CDN path shows up there.

The frame is cross-origin, and the system webview throttles `requestAnimationFrame`, CSS
transitions and animations in it until the user first clicks inside it. So never let what the app
shows depend on a transition or animation finishing (set the final state directly; animate only
as decoration), and start game loops and canvas animations from a click ("Click to play").

## Data: `window.dial`

Before your scripts run, the page has `window.dial`:
- `dial.onChange(cb)`: calls `cb(dial)` once the data arrives and after every change (an item
  saved from the chat, an edit, the agent). Render from it; never hard-code the user's data in the
  HTML.
- `dial.type`: `{id, name, description, icon, accent, fields}`.
- `dial.items`: `[{id, created, updated, fields, done}]`, in the user's order. `fields` follows
  the Type's `fields` (a list of `{key, label, kind}`; kinds text, longtext, markdown, list,
  steps, image, images, time `HH:MM`, date `YYYY-MM-DD`, datetime `YYYY-MM-DD HH:MM`, number,
  url, tags, rating 0-5, toggle, json). With no fields, items keep any keys.
- `await dial.add(fields)` → the new item; `await dial.update(id, {fields, done})` (a `null`
  field clears it); `await dial.remove(id)`; `await dial.move(id, index)`.
- `dial.state` and `await dial.setState(object)`: the app's own JSON (settings, selected city,
  game progress, cached results), up to 512 KB. Do not call it from inside `onChange`.
- `dial.image(name)`: a data URL for an image field's value (asset name), or null while it loads.
  `await dial.saveImage(fileOrDataUrl)` stores a picture the user drops or picks and returns the
  name to put in an image field.
- `dial.theme`: `"light"` or `"dark"`, as Dial is shown now. The page also gets Dial's colours and
  fonts as CSS variables that follow the theme: `--dial-bg`, `--dial-surface`, `--dial-raised`,
  `--dial-hover`, `--dial-border`, `--dial-border-strong`, `--dial-text`, `--dial-text-muted`,
  `--dial-accent`, `--dial-on-accent`, `--dial-success`, `--dial-warning`, `--dial-danger`,
  `--dial-font-ui`, `--dial-font-mono`. Give each a fallback: `var(--dial-bg, Canvas)`.
- `dial.notify(title, body)`: a system notification. `dial.open(url)`: opens a link in the user's
  browser (plain `<a href="https://...">` links do this by themselves).

Let the user add, edit and remove items in the app itself, not only through the chat. Use
`fields` for what each saved thing is, `state` for everything else.

## Quality bar

- Start from Dial's look: build the page, cards, buttons and inputs on the `--dial-*` variables so
  the app matches the window in light and dark. Leave them only where the content calls for its
  own look, as below.
- Design for the content: a distinctive look that fits it (a cookbook's warm serif and paper, a
  weather app's sky gradients that follow the conditions, a game's own art). Pick a type scale, a
  palette with good contrast and consistent spacing; use the Type's `accent`.
- Real states: a welcoming empty state that says what to do, loading skeletons, errors.
- Responsive, keyboard-friendly, smooth but restrained motion, `prefers-color-scheme` unless the
  look is the point, `prefers-reduced-motion` respected.
- Games: click or press a key to start, keyboard and pointer controls, pause, restart, score and
  best score in `state`, a steady `requestAnimationFrame` loop, canvas scaled for the device pixel
  ratio. The frame needs a click before it receives keys: say so on the start screen.
- No placeholder text, lorem ipsum or dead buttons. Everything shown works.

## Build and check

1. For custom apps send one `types_update` with `changes.html` and any
   field definitions together (`types_create` if the Type itself doesn't exist).
2. Save supplied items once with `types_add_item`. Read back `types_items` and compare records,
   links, sections and measurements with the source. Report omissions, even for partial saves.
3. For every batch of writes, including saves, inspect a fresh `types_screenshot` for the same
   Type ID. Check populated content, legibility, overflow, contrast and console errors. For design
   changes capture before too, then check both desktop and narrow viewports. Never use Computer
   Use to inspect Types. If capture fails, state the gap. Test changed interactions safely with
   `types_run` (`inspect`, `click`
   or `fill` with a CSS `selector`; `fill` also takes `value`). Fix concrete problems with
   `types_source` then `types_edit`, and recheck the fix.
