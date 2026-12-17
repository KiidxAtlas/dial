const JPEG = "data:image/jpeg;base64,";
const MAX_EDGE = 1280;
const IDLE_FPS = 2;
const SEND_FPS = 8;

function previewRate(fps: number): MediaTrackConstraints {
  return { frameRate: { ideal: fps, max: fps } };
}

/** The picker owns consent. Never fall back to a camera or a broader capture source. */
export async function openLiveScreen(onEnded: () => void, signal?: AbortSignal): Promise<{
  preview: MediaStream;
  frame: () => Promise<string>;
  stop: () => void;
}> {
  const video = document.createElement("video");
  const canvas = document.createElement("canvas");
  const context = canvas.getContext("2d");
  if (!context || !navigator.mediaDevices?.getDisplayMedia || !video.requestVideoFrameCallback) {
    throw new Error("Live screen sharing is unavailable in this webview.");
  }
  video.muted = true;
  video.playsInline = true;
  const stream = await navigator.mediaDevices.getDisplayMedia({ video: previewRate(IDLE_FPS), audio: false });
  const [track] = stream.getVideoTracks();
  let stopped = false;
  let cancelWait: (() => void) | undefined;

  // A webview can ignore rate changes. Never block the fresh-frame deadline,
  // reopen the picker or fall back to a cached frame if tuning fails.
  async function setRate(fps: number) {
    try {
      await track.applyConstraints(previewRate(fps));
    } catch { /* Best effort on the original track only. */ }
  }

  function stop() {
    if (stopped) return;
    stopped = true;
    signal?.removeEventListener('abort', stop);
    cancelWait?.();
    track?.removeEventListener("ended", ended);
    for (const source of stream.getTracks()) source.stop();
    video.srcObject = null;
    canvas.width = 0;
  }

  function ended() {
    if (stopped) return;
    stop();
    onEnded();
  }

  function checkLive() {
    if (stopped || track?.readyState !== "live" || !track.enabled || track.muted) {
      throw new Error("Screen sharing ended or was interrupted.");
    }
  }

  async function waitForVideo(ready: Promise<void>) {
    const interrupted = new Promise<never>((_, reject) => {
      cancelWait = () => reject(new Error("No fresh screen frame available."));
    });
    const timer = setTimeout(cancelWait!, 3000);
    try {
      await Promise.race([ready, interrupted]);
      checkLive();
    } finally {
      clearTimeout(timer);
      cancelWait = undefined;
    }
  }

  try {
    // The system picker itself cannot be cancelled. Release a late grant before playback.
    if (signal?.aborted) throw new Error('Screen sharing stopped.');
    signal?.addEventListener('abort', stop, { once: true });
    if (track?.readyState !== "live") throw new Error("No live screen selected.");
    track.addEventListener("ended", ended);
    video.srcObject = stream;
    await waitForVideo(video.play());
  } catch (error) {
    stop();
    throw error;
  }

  const frame = async () => {
    if (cancelWait) throw new Error("Already waiting for a screen frame.");
    try {
      checkLive();
      // Do not resubmit the last decoded image when sharing freezes or is revoked.
      let id: number | undefined;
      try {
        void setRate(SEND_FPS);
        await waitForVideo(new Promise<void>((resolve) => {
          id = video.requestVideoFrameCallback(() => resolve());
        }));
      } finally {
        if (id !== undefined) video.cancelVideoFrameCallback(id);
        if (!stopped) void setRate(IDLE_FPS);
      }
      checkLive();
      const { videoWidth: width, videoHeight: height } = video;
      if (!width || !height || video.readyState < 2) throw new Error("Screen frame unavailable.");
      const scale = Math.min(1, MAX_EDGE / Math.max(width, height));
      canvas.width = Math.max(1, Math.round(width * scale));
      canvas.height = Math.max(1, Math.round(height * scale));
      context.drawImage(video, 0, 0, canvas.width, canvas.height);
      const url = canvas.toDataURL("image/jpeg", 0.8);
      if (!url.startsWith(JPEG) || url.length === JPEG.length) throw new Error("Could not encode screen frame.");
      return url.slice(JPEG.length);
    } catch (error) {
      stop();
      throw error;
    } finally {
      canvas.width = 0;
    }
  };
  return { frame, stop, preview: stream };
}
