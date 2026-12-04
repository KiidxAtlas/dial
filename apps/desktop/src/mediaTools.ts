// Video and audio attachments reach the model through local tools: FFmpeg pulls frames and audio
// clips, whisper.cpp turns speech into text. The composer says which are missing and sets them up.
import { reactive } from "vue";
import { isTauri } from "@tauri-apps/api/core";
import { setupApi, showToast, type DoctorReport } from "./bridge";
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

export const mediaTools = reactive({
  report: null as DoctorReport | null,
  /** Id of the tool being set up. */
  installing: "",
});

let loading: Promise<void> | null = null;
/** Read what is installed once per app run (and after a setup). */
export function loadMediaTools(force = false): Promise<void> {
  if (!isTauri()) return Promise.resolve();
  if (loading && !force) return loading;
  loading = setupApi.doctor().then((report) => { mediaTools.report = report; }, () => { loading = null; });
  return loading;
}

/** Show what setting `tool` up runs, and run it once the user agrees. */
export async function installMediaTool(tool: MediaTool): Promise<void> {
  if (mediaTools.installing) return;
  mediaTools.installing = tool.id;
  try {
    const plan = (await setupApi.fix(tool.id, false)).trim();
    const { ask } = await import("@tauri-apps/plugin-dialog");
    const ok = await ask(`${plan || `Dial will install ${tool.name}.`}\n\nDial needs ${tool.name} ${tool.why} in attached files.`, { title: `Set up ${tool.name}?`, okLabel: "Install", cancelLabel: "Not now" });
    if (!ok) return;
    await setupApi.fix(tool.id, true);
    await loadMediaTools(true);
    showToast(mediaTools.report?.capabilities.some((c) => c.id === tool.id && c.installed) ? `${tool.name} is set up` : `${tool.name} setup finished, but Dial can't find it yet. See Settings › Health & setup.`);
  } catch (e) {
    showToast(`Couldn't set up ${tool.name}: ${String(e)}`);
  } finally {
    mediaTools.installing = "";
  }
}
