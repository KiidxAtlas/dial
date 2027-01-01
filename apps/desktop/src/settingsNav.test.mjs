import assert from "node:assert/strict";
import test from "node:test";
import { APP_ROWS, entryOf, navGroups, pageInfo, pageOfSetting, PAGES, resolvePage } from "./settingsNav.ts";

// The engine's tabs and the sections each holds (schema.rs `LAYOUT` after `settings_group`).
const ENGINE = {
  Common: ["Common"],
  Appearance: ["Theme", "Symbols", "Composer", "Status Line", "Display", "Notifications", "Read-aloud", "Microphone", "Dictation", "Live voice"],
  Keys: ["Input", "Terminal"],
  Model: ["Context", "Requests", "Roles & Sampling", "Project understanding", "Cache warming"],
  Compaction: ["When to compact"],
  Connections: ["Configuration"],
  Safety: ["Approvals", "Sandbox", "Secrets", "Portable rules"],
  Tools: ["Shell", "Web", "Browser"],
  Memory: ["Memory", "Semantic memory"],
  Learning: ["Laya", "Training"],
  Experimental: ["Reasoning"],
  Advanced: ["Runtime", "Local worker"],
};

test("every engine tab and section lands on exactly one listed page", () => {
  const engineIds = new Set([...PAGES.filter(p => p.engineOnly).map(p => p.id), 'engine:Experimental']);
  const ids = navGroups({ project: true, engineIds }).flatMap(g => g.pages.flatMap(p => p.members.map(m => m.id)));
  for (const [tab, sections] of Object.entries(ENGINE)) {
    for (const section of sections) {
      const page = pageOfSetting({ tab, section, key: `x.${section}` });
      assert.equal(ids.filter(id => id === page).length, 1, `${tab} › ${section} → ${page}`);
    }
  }
  assert.equal(new Set(PAGES.map((p) => p.id)).size, PAGES.length, "page ids are unique");
});

test("settings are filed by purpose, not by owner", () => {
  assert.equal(pageOfSetting({ tab: "Appearance", section: "Read-aloud", key: "voice.tts.backend" }), "voice");
  assert.equal(pageOfSetting({ tab: "Appearance", section: "Configuration", key: "voice.live.barge_in" }), "voice");
  assert.equal(pageOfSetting({ tab: "Appearance", section: "Notifications", key: "ui.bell" }), "notifications");
  assert.equal(pageOfSetting({ tab: "Appearance", section: "Theme", key: "ui.symbols" }), "appearance");
  assert.equal(pageOfSetting({ tab: "Common", section: "Common", key: "ui.theme" }), "overview");
  assert.equal(pageOfSetting({ tab: "Safety", section: "Approvals", key: "approval" }), "safety");
  assert.equal(pageOfSetting({ tab: "Connections", section: "Configuration", key: "mcp" }), "integrations");
  assert.equal(pageOfSetting({ tab: "Plugins", section: "X", key: "p" }), "engine:Plugins", "an unknown tab keeps a page of its own");
  assert.equal(pageOfSetting({ tab: "constructor", key: "c" }), "engine:constructor");
});

test("old page ids still open the page that now holds them", () => {
  assert.equal(resolvePage(""), "overview");
  assert.equal(resolvePage("background"), "appearance");
  assert.equal(resolvePage("maintenance"), "storage");
  assert.equal(resolvePage("permissions"), "safety");
  assert.equal(resolvePage("folders"), "safety");
  assert.equal(resolvePage("engine:Voice"), "voice");
  assert.equal(resolvePage("engine:Memory"), "memory");
  assert.equal(resolvePage("engine:Connections"), "integrations");
  assert.equal(resolvePage("engine:Keys"), "keyboard");
  assert.equal(resolvePage("engine:Plugins"), "engine:Plugins");
  assert.equal(resolvePage("providers"), "providers");
  for (const id of ["updates", "health", "library", "providers", "roles", "images", "training", "appearance", "usage", "skills", "extensions", "checks", "memory", "schedules", "integrations", "computer", "routines", "companion", "voice", "features", "boards", "vm", "experimental", "privacy", "devices"]) {
    assert.ok(pageInfo(resolvePage(id)), id);
  }
  for (const [old, now] of [["schedules", "routines"], ["boards", "devices"], ["vm", "devices"], ["experimental", "engine:Experimental"], ["engine:Experimental", "engine:Experimental"]]) assert.equal(resolvePage(old), now);
  // A menu entry with no page of its own opens its first tab.
  assert.equal(resolvePage("features"), "companion");
  assert.equal(resolvePage("model-settings"), "model");
});
test("the sidebar lists engine pages only with a project, and only those the engine fills", () => {
  const ids = (g) => g.flatMap((x) => x.pages.flatMap((p) => p.members.map((m) => m.id)));
  const none = ids(navGroups({ project: false, engineIds: null }));
  assert.ok(!none.includes("model") && !none.includes("keyboard"));
  assert.ok(none.includes("websearch"), "a search key needs no project");
  assert.ok(none.includes("providers") && none.includes("voice"));
  assert.ok(none.includes("devices") && none.includes("routines"));
  const loading = ids(navGroups({ project: true, engineIds: null }));
  assert.ok(loading.includes("advanced"), "listed while the engine loads");
  const loaded = ids(navGroups({ project: true, engineIds: new Set(["model", "tools", "engine:Plugins"]) }));
  assert.ok(loaded.includes("model") && loaded.includes("engine:Plugins"));
  assert.ok(!loaded.includes("advanced") && !loaded.includes("keyboard"));
  const groups = navGroups({ project: true, engineIds: null });
  const populated = navGroups({ project: true, engineIds: new Set(Object.keys(ENGINE).map(tab => pageOfSetting({ tab, key: 'x' }))) });
  assert.deepEqual(populated.map(g => g.title), ["Set up", "Preferences", "Safety", "Features", "Advanced"]);
  assert.deepEqual(ids(groups).sort(), PAGES.filter(p => !p.hub).map(p => p.id).sort(), "every page is reachable, hubs only as menu entries");
  const compact = groups.flatMap(g => g.pages.map(p => p.shortLabel ?? p.label));
  assert.equal(new Set(compact).size, compact.length, "compact navigation labels are unambiguous");
});

test("setup comes first, expert pages last, and related pages are tabs", () => {
  const groups = navGroups({ project: true, engineIds: null });
  const menu = Object.fromEntries(groups.map(g => [g.id, g.pages.map(p => p.shortLabel ?? p.label)]));
  assert.deepEqual(menu, {
    setup: ["Home", "Updates", "Models", "Connectors", "Skills", "Web search"],
    preferences: ["Appearance", "Voice", "Notifications", "Keyboard"],
    safety: ["Permissions", "Privacy"],
    features: ["Companion", "Identities", "Types", "Routines", "Memory", "Computer & Chrome"],
    advanced: ["Model tuning", "Tools", "Learning", "Hooks & SSH", "Boards & VMs", "Storage", "Runtime"],
  });
  const tabs = (id) => groups.flatMap(g => g.pages).find(p => p.id === id).members.map(m => m.id);
  assert.deepEqual(tabs("models"), ["providers", "library", "roles", "usage"]);
  assert.equal(resolvePage("models"), "providers");
  assert.deepEqual(tabs("updates"), ["updates", "health"]);
  assert.deepEqual(tabs("storage"), ["storage", "transfer"]);
  assert.equal(pageOfSetting({ tab: "Appearance", section: "Screen replay", key: "replay.audio" }), "privacy");
  assert.equal(pageOfSetting({ tab: "Safety", key: "sandbox.serial_ports" }), "devices");
  assert.equal(pageOfSetting({ tab: "Safety", key: "sandbox.mode" }), "safety");
  assert.equal(pageOfSetting({ tab: "Tools", section: "Web", key: "web.search_provider" }), "websearch");
  assert.deepEqual(tabs("appearance"), ["appearance"]);
  assert.deepEqual(tabs("notifications"), ["notifications"]);
  assert.equal(entryOf("notifications"), "notifications");
  assert.deepEqual(tabs("model-settings"), ["model", "compaction", "images", "training"]);
  assert.deepEqual(tabs("tools"), ["tools", "checks"]);
  assert.equal(entryOf("voice"), "voice");
  assert.equal(entryOf("overview"), "overview");
  // Without an engine, an entry whose lead page is engine-only still opens its other tabs.
  const bare = navGroups({ project: true, engineIds: new Set() }).flatMap(g => g.pages);
  assert.deepEqual(bare.find(p => p.id === "tools").members.map(m => m.id), ["checks"]);
  assert.deepEqual(bare.find(p => p.id === "model-settings").members.map(m => m.id), ["images", "training"]);
  assert.ok(!bare.some(p => p.id === "advanced"), "an entry with nothing to show is not listed");
});

test("every app row search can open sits on a listed page", () => {
  for (const row of APP_ROWS) assert.ok(PAGES.some(p => p.id === row.page && !p.hub), `${row.label} → ${row.page}`);
  assert.equal(new Set(APP_ROWS.map(r => `${r.page}:${r.label}`)).size, APP_ROWS.length);
});
