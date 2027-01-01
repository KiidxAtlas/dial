// Video and audio attachments reach the model through local tools: FFmpeg pulls frames and audio
// clips, whisper.cpp turns speech into text. The composer says which are missing and sets them up.
import type { DoctorReport } from './bridge';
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
