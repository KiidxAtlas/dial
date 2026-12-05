import assert from "node:assert/strict";
import test from "node:test";
import { engineMenu, menuEntry, pairTabs, pairedTab } from "./settingsNav.ts";

const TABS = ["Common", "Model", "Safety", "Tools", "Memory", "Learning", "Connections", "Appearance", "Keys", "Advanced", "Experimental"];

test("the engine menu drops the tabs that repeat a desktop page and folds the rare ones", () => {
  assert.deepEqual(engineMenu(TABS), {
    main: ["Common", "Model", "Safety", "Tools", "Appearance", "Keys"],
    more: ["Learning", "Advanced", "Experimental"],
  });
  assert.deepEqual(engineMenu(["Common", "Plugins", "constructor"]), { main: ["Common", "Plugins", "constructor"], more: [] }, "an unknown tab keeps its own entry");
  assert.deepEqual(engineMenu([]), { main: [], more: [] });
});

test("a paired engine tab is a second tab on its desktop page", () => {
  assert.equal(pairedTab("memory", TABS), "Memory");
  assert.equal(pairedTab("integrations", TABS), "Connections");
  assert.equal(pairedTab("skills", TABS), null);
  assert.equal(menuEntry("engine:Memory", TABS), "memory");
  assert.equal(menuEntry("engine:Model", TABS), "engine:Model");
  assert.equal(menuEntry("memory", TABS), "memory");
  const tabs = [{ id: "memory", label: "Saved memory" }, { id: "engine:Memory", label: "Memory settings" }];
  assert.deepEqual(pairTabs("memory", TABS), tabs);
  assert.deepEqual(pairTabs("engine:Memory", TABS), tabs);
  assert.deepEqual(pairTabs("engine:Connections", TABS)?.map((t) => t.id), ["integrations", "engine:Connections"]);
  assert.equal(pairTabs("engine:Model", TABS), null);
  assert.equal(pairTabs("overview", TABS), null);
});

test("an engine without the tab leaves the desktop page alone", () => {
  const old = ["Common", "Model"];
  assert.equal(pairedTab("memory", old), null);
  assert.equal(pairTabs("memory", old), null);
  assert.equal(menuEntry("engine:Memory", old), "engine:Memory");
  assert.equal(pairTabs("memory", []), null, "before the engine's settings load");
});
