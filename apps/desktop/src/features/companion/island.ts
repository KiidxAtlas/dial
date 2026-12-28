import { Channel, invoke, isTauri } from "@tauri-apps/api/core";
import { createApp, ref } from "vue";
import "../../styles.css";
import { appearancePreference, applyAppearanceTo, systemThemeQuery } from "../../appearancePrefs";
import VoiceIsland from "./VoiceIsland.vue";

type View = {
  generation: number;
  stage: "Listening" | "Thinking" | "Working" | "Speaking";
  title: string;
  preview: string | null;
};

const darkQuery = systemThemeQuery();
const applyTheme = () => applyAppearanceTo(document.documentElement, appearancePreference.read(), darkQuery?.matches ?? true);
applyTheme();
darkQuery?.addEventListener("change", applyTheme);
window.addEventListener("storage", event => {
  if (event.key === null || event.key === appearancePreference.key) applyTheme();
});
const native = isTauri() && !(import.meta.env.DEV && new URLSearchParams(location.search).has("preview"));
const view = ref<View | null>(null);
function act(open: boolean) {
  if (!view.value) return;
  if (!native) { view.value = null; return; }
  void invoke("voice_island_action", { generation: view.value.generation, open });
}
window.addEventListener("keydown", event => {
  if (event.key === "Escape" && !event.isComposing) act(false);
});
createApp(VoiceIsland, { view, act }).mount("#app");
if (native) {
  const updates = new Channel<View | null>(next => { view.value = next; });
  void invoke("voice_island_subscribe", { updates });
} else if (import.meta.env.DEV) {
  const query = new URLSearchParams(location.search);
  view.value = { generation: 1, stage: (query.get("stage") as View["stage"]) ?? "Listening", title: "Dial", preview: query.get("preview") };
}
