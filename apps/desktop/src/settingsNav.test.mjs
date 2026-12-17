import assert from "node:assert/strict";
import test from "node:test";
import { navGroups, pageInfo, pageOfSetting, PAGES, resolvePage } from "./settingsNav.ts";

// The engine's tabs and the sections each holds (schema.rs `LAYOUT` after `settings_group`).
const ENGINE = {
  Common: ["Common"],
  Appearance: ["Theme", "Symbols", "Composer", "Status Line", "Display", "Notifications", "Read-aloud", "Dictation", "Live voice"],
  Keys: ["Input", "Terminal"],
  Model: ["Context", "Requests", "Roles & Sampling", "Project understanding", "Cache warming"],
  Compaction: ["When to compact"],
  Connections: ["Configuration"],
  Safety: ["Approvals", "Sandbox", "Secrets", "Portable rules"],
  Tools: ["Shell", "Web", "Browser"],
  Memory: ["Memory", "Semantic memory"],
  Learning: ["Laya", "Training"],
  Advanced: ["Runtime", "Local worker"],
  Experimental: ["Reasoning"],
};

test("every engine tab and section lands on exactly one listed page", () => {
  const ids = new Set(PAGES.map((p) => p.id));
  for (const [tab, sections] of Object.entries(ENGINE)) {
    for (const section of sections) {
      const page = pageOfSetting({ tab, section, key: `x.${section}` });
      assert.ok(ids.has(page), `${tab} › ${section} → ${page}`);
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
  for (const id of ["updates", "health", "library", "providers", "roles", "images", "training", "appearance", "usage", "skills", "extensions", "checks", "memory", "schedules", "integrations"]) {
    assert.ok(pageInfo(resolvePage(id)), id);
  }
});
test("the sidebar lists engine pages only with a project, and only those the engine fills", () => {
  const ids = (g) => g.flatMap((x) => x.pages.map((p) => p.id));
  const none = ids(navGroups({ project: false, engineIds: null }));
  assert.ok(!none.includes("model") && !none.includes("keyboard"));
  assert.ok(none.includes("providers") && none.includes("voice"));
  const loading = ids(navGroups({ project: true, engineIds: null }));
  assert.ok(loading.includes("experimental"), "listed while the engine loads");
  const loaded = ids(navGroups({ project: true, engineIds: new Set(["model", "tools", "engine:Plugins"]) }));
  assert.ok(loaded.includes("model") && loaded.includes("engine:Plugins"));
  assert.ok(!loaded.includes("experimental") && !loaded.includes("keyboard"));
  const groups = navGroups({ project: true, engineIds: null });
  assert.deepEqual(groups.map(g => g.title), ["General", "Models", "Agent", "Features", "This project", "System", "Advanced tools"]);
  assert.ok(groups.find(g => g.id === "project").pages.every(p => !p.noProject));
  assert.deepEqual(ids(groups).sort(), PAGES.map(p => p.id).sort());
  const compact = groups.flatMap(g => g.pages.map(p => p.shortLabel ?? p.label));
  assert.equal(new Set(compact).size, compact.length, "compact navigation labels are unambiguous");
});
