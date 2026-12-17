import assert from 'node:assert/strict';
import { test } from 'node:test';
import { chromium } from 'playwright';
import { createServer } from 'vite';

test('Live pulls fresh, bounded JPEGs and releases a revoked share during a pending pull', async () => {
  const server = await createServer({ server: { host: '127.0.0.1', strictPort: false, hmr: false, watch: null } });
  let browser;
  try {
    await server.listen();
    browser = await chromium.launch();
    const page = await browser.newPage();
    await page.goto(`http://127.0.0.1:${server.httpServer.address().port}/@vite/client`);
    const { result, timings } = await page.evaluate(async benchmark => {
      const { openLiveScreen } = await import('/src/features/companion/liveScreen.ts');
      const canvas = document.createElement('canvas');
      canvas.width = 1920;
      canvas.height = 1080;
      const ctx = canvas.getContext('2d');
      const stream = canvas.captureStream(0);
      const [track] = stream.getVideoTracks();
      let constraints, ended = 0;
      const rates = [];
      track.applyConstraints = async ({ frameRate }) => {
        rates.push(frameRate.max);
        if (rates.length === 1) throw new Error('Unsupported frame rate');
      };
      navigator.mediaDevices.getDisplayMedia = async options => { constraints = options; return stream; };
      const paint = color => {
        ctx.fillStyle = color;
        ctx.fillRect(0, 0, canvas.width, canvas.height);
        track.requestFrame();
      };
      const opening = openLiveScreen(() => ended++);
      paint('black');
      const screen = await opening;
      const sample = async color => {
        const pending = screen.frame();
        paint(color);
        const bytes = Uint8Array.from(atob(await pending), c => c.charCodeAt(0));
        const image = await createImageBitmap(new Blob([bytes]));
        const pixel = document.createElement('canvas').getContext('2d');
        pixel.drawImage(image, 0, 0);
        const red = pixel.getImageData(0, 0, 1, 1).data[0];
        const size = [image.width, image.height];
        image.close();
        return [bytes[0], bytes[1], ...size, red > 128];
      };
      const first = await sample('white');
      const second = await sample('black');
      const pullRates = rates.slice();
      // Opt-in microbenchmark: synthetic 1080p source through the real capture/encode path.
      const timings = [];
      if (benchmark) {
        for (let i = 0; i < 40; i++) {
          const start = performance.now();
          const frame = screen.frame();
          paint(i % 2 ? 'black' : 'white');
          await frame;
          timings.push(performance.now() - start);
        }
      }
      const pending = screen.frame();
      track.dispatchEvent(new Event('ended'));
      const rejected = await pending.then(() => false, () => true);
      screen.stop();
      return { result: { constraints, pullRates, first, second, rejected, ended, state: track.readyState }, timings };
    }, process.env.DIAL_LIVE_BENCH === '1');
    if (timings.length) {
      timings.sort((a, b) => a - b);
      console.log(`Synthetic frame to JPEG, 40 samples: p50 ${timings[19].toFixed(1)} ms, p95 ${timings[37].toFixed(1)} ms`);
    }
    assert.deepEqual(result, {
      constraints: { video: { frameRate: { ideal: 2, max: 2 } }, audio: false },
      pullRates: [8, 2, 8, 2], first: [255, 216, 1280, 720, true], second: [255, 216, 1280, 720, false],
      rejected: true, ended: 1, state: 'ended',
    });
  } finally {
    try { await browser?.close(); } finally { await server.close(); }
  }
});
