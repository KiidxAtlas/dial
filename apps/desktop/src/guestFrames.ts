// The App panel's picture of the guest's screen: frames are announced by sequence number, pulled as
// raw bytes (whole, or only the rectangles that changed) and drawn onto the canvas, newest first.
import { computed, ref, watch } from "vue";
import { useDocumentVisible } from "./documentVisible";
import { appRunnerApi, appRunnerMessage, parseFramePacket, type AppFrame, type AppRunInfo, type FramePacket } from "./appRunner";

type Read<T> = { readonly value: T };

export function useGuestFrames(pane: {
  active: () => boolean;
  root: () => string;
  /** The pane's current scope: a pull started under an older one is dropped. */
  scope: () => number;
  run: Read<AppRunInfo | null>;
  live: Read<boolean>;
  /** The frame on screen; set here as each one is drawn. */
  frame: { value: AppFrame | null };
  canvas: Read<HTMLCanvasElement | null>;
  onFailure: () => void;
}) {
  const { run, live, frame, canvas } = pane;
  const frameError = ref("");
  const shown = useDocumentVisible();
  const visible = computed(() => pane.active() && shown.value);
  /** The newest frame Dial has announced, and whether a pull of the bytes is running. */
  let wanted = 0;
  let pulling = false;
  /** The screen's pixels as last drawn: changed rectangles are written into it, then onto the canvas. */
  let picture: ImageData | null = null;

  /** A frame `seq` is ready: pull the newest bytes unless a pull is already on its way. */
  function want(seq: number) {
    wanted = Math.max(wanted, seq);
    const r = run.value;
    if (!pulling && r && visible.value) void pull(pane.scope(), r.runId, pane.root());
  }

  /**
   * Fetch and draw until the newest announced frame is on screen. Each fetch asks for what changed
   * since the frame shown, so a busy screen sends only its changed tiles and frames that arrived
   * meanwhile are folded into one fetch, never queued.
   */
  async function pull(mine: number, runId: string, root: string) {
    pulling = true;
    const current = () => mine === pane.scope() && run.value?.runId === runId && live.value && visible.value;
    try {
      while (current() && (!frame.value || wanted > frame.value.seq)) {
        const since = picture && frame.value ? frame.value.seq : null;
        const bytes = await appRunnerApi.frameBytes(runId, root, since);
        if (!current()) return;
        const packet = parseFramePacket(bytes);
        if (!packet || (frame.value && packet.seq < frame.value.seq)) break;
        if (!apply(packet)) {
          // A delta that does not fit what is drawn: start over from the whole frame.
          picture = null;
          continue;
        }
        frameError.value = "";
        frame.value = { kind: "frame", runId, workspaceRoot: root, seq: packet.seq, width: packet.width, height: packet.height };
        if (packet.seq >= wanted) break;
      }
    } catch (e) {
      if (current()) {
        // Release held keys against the last valid frame, then block input until a fresh picture arrives.
        pane.onFailure();
        frame.value = null;
        picture = null;
        frameError.value = appRunnerMessage(e);
      }
    } finally {
      pulling = false;
      // A new run may have announced its only frame while the old pull was in flight.
      if (wanted && (mine !== pane.scope() || run.value?.runId !== runId)) want(wanted);
    }
  }

  /** Write a packet's rectangles into the picture and onto the canvas. False if it is a delta for another picture. */
  function apply(packet: FramePacket): boolean {
    if (packet.full) picture = new ImageData(packet.width, packet.height);
    const pic = picture;
    if (!pic || pic.width !== packet.width || pic.height !== packet.height) return false;
    const stride = pic.width * 4;
    for (const r of packet.rects) {
      const row = r.w * 4;
      for (let y = 0; y < r.h; y++) {
        pic.data.set(r.rgba.subarray(y * row, (y + 1) * row), (r.y + y) * stride + r.x * 4);
      }
    }
    const el = canvas.value;
    const ctx = el?.getContext("2d");
    if (!el || !ctx) return true;
    if (packet.full || el.width !== pic.width || el.height !== pic.height) {
      paint();
    } else {
      for (const r of packet.rects) ctx.putImageData(pic, 0, 0, r.x, r.y, r.w, r.h);
    }
    return true;
  }

  /** Draw the whole picture, sizing the canvas to the guest's pixels (also for a canvas that mounts late). */
  function paint() {
    const el = canvas.value;
    const pic = picture;
    if (!el || !pic) return;
    if (el.width !== pic.width || el.height !== pic.height) {
      el.width = pic.width;
      el.height = pic.height;
    }
    el.getContext("2d")?.putImageData(pic, 0, 0);
  }
  watch([canvas, visible], () => {
    if (visible.value) paint();
  });
  watch(visible, shown => {
    if (shown && wanted) want(wanted);
  });

  /** Drop the picture, so the next pull starts from a whole frame. */
  function forgetPicture() {
    wanted = 0;
    picture = null;
    frameError.value = "";
  }
  watch(() => run.value?.runId, forgetPicture, { flush: "sync" });

  return { want, forgetPicture, frameError };
}
