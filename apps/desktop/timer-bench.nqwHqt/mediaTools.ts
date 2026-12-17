// Video and audio attachments reach the model through local tools: FFmpeg pulls frames and audio
// clips, whisper.cpp turns speech into text. The composer says which are missing and sets them up.
import { isTauri } from "@tauri-apps/api/core";
import { ref } from "vue";
import { showToast, type DoctorReport } from "./bridge";
import { capabilitySetup, checkCapabilities, installCapabilities, reviewCapabilities } from "./capabilitySetup";
import { ui } from "./ui";
import { mediaKind } from "./attachmentFormats";

export { mediaKind };

/** A tool media needs, by its `dial doctor` id. */
export interface MediaTool { id: "ffmpeg" | "whisper-cpp"; name: string; why: string }

const FFMPEG: MediaTool = { id: "ffmpeg", name: "FFmpeg", why: "to see frames and hear audio" };
const WHISPER: MediaTool = { id: "whisper-cpp", name: "whisper.cpp", why: "to transcribe speech" };

/**
 * The tools these attachments need that `report` says are missing. An unknown report (still
 * loading, no engine) or a capability the engine doesn't list asks for nothing.
 */
export function missingMediaTools(names: readonly string[], report: Pick<DoctorReport, "capabilities"> | null): MediaTool[] {
  if (!report) return [];
  // Video needs whisper.cpp too: its sound track is transcribed like an audio file.
  const needed = names.some((name) => mediaKind(name)) ? [FFMPEG, WHISPER] : [];
  return needed.filter((tool) => report.capabilities.some((c) => c.id === tool.id && !c.installed));
}

export const mediaTools = capabilitySetup;

export function loadMediaTools() {
  if (isTauri()) return checkCapabilities();
}

export const reviewingMedia = ref(false);
/** Review all missing steps for this feature at once; keep sending without setup available. */
export async function installMediaTools(tools: readonly MediaTool[]) {
  if (reviewingMedia.value || capabilitySetup.installing || !tools.length) return;
  const items = tools.flatMap((tool) => capabilitySetup.report?.capabilities.find((row) => row.id === tool.id && !row.installed) ?? []);
  if (!items.length) return;
  if (items.some((item) => item.setupBlocker)) {
    ui.settingsTab = "health";
    ui.settingsOpen = true;
    return;
  }
  reviewingMedia.value = true;
  try {
    const plan = await reviewCapabilities(items);
    const { ask } = await import("./confirmation");
    if (!await ask(plan, { title: "Set up recording support?", okLabel: "Install", cancelLabel: "Not now" })) return;
    const result = await installCapabilities(items);
    showToast(result.error || result.notice || "Recording support is set up and verified");
  } catch (e) {
    showToast(`Couldn't set up recording support: ${String(e)}`);
  } finally {
    reviewingMedia.value = false;
  }
}
