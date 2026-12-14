import { Channel, invoke, isTauri } from "@tauri-apps/api/core";
import { createApp, ref } from "vue";
import "@fontsource-variable/space-grotesk/wght.css";
import VoiceIsland from "./VoiceIsland.vue";

type View = {
  generation: number;
  stage: "Listening" | "Thinking" | "Working" | "Speaking";
  title: string;
  preview: string | null;
};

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
  view.value = { generation: 1, stage: "Listening", title: "Dial", preview: new URLSearchParams(location.search).get("preview") };
}
