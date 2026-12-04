import { performance } from 'node:perf_hooks';
import { createServer } from 'vite';
import { watch } from 'vue';

// Keep the stream and renderer options identical for before/after comparisons.
const reply = Array.from({ length: 80 }, (_, i) => [
  `### Step ${i + 1}`,
  'The **streaming reply** can explain a change, link to [the guide](https://example.org/guide), and point out `src/app.ts`. The detail matters when reviewing a patch.',
  '- Check the input and record the observed results.\n  - Reuse existing tests.\n- Report any remaining limitations.',
  '```ts\nconst values = [1, 2, 3];\nconsole.log(values.map(n => n * 2));\n```',
  '> Note: this result is from the local run.',
  '| Case | Result |\n| --- | --- |\n| Ready | Passed |',
  'The next section follows after a short explanation.',
].join('\n\n')).join('\n\n');
const vite = await createServer({
  configFile: false,
  optimizeDeps: { noDiscovery: true },
  server: { middlewareMode: true, hmr: false, watch: null },
});
try {
  const { createMarkdownStream, renderMarkdownParts, highlighterVersion } = await vite.ssrLoadModule('/src/markdown.ts');
  function replay() {
    const render = createMarkdownStream?.() ?? renderMarkdownParts;
    let total = 0, worst = 0;
    for (let end = 50; end < reply.length + 50; end += 50) {
      const start = performance.now();
      render(reply.slice(0, end), true);
      const elapsed = performance.now() - start;
      total += elapsed;
      worst = Math.max(worst, elapsed);
    }
    return { total, worst };
  }
  replay(); // Warm the parser before timing three replays.
  console.log(`${createMarkdownStream ? 'incremental' : 'full'}: ${reply.length} bytes, ${Math.ceil(reply.length / 50)} updates`);
  for (let run = 1; run <= 3; run++) {
    const { total, worst } = replay();
    console.log(`run ${run}: total ${total.toFixed(2)} ms; worst update ${worst.toFixed(2)} ms`);
  }
  // The replay is synchronous (plain code in both versions); drain its lazy import before closing Vite.
  if (createMarkdownStream && !highlighterVersion.value) await new Promise((resolve, reject) => {
    const stop = watch(highlighterVersion, () => {
      clearTimeout(timeout);
      stop();
      resolve();
    });
    const timeout = setTimeout(() => {
      stop();
      reject(new Error('benchmark grammar did not load'));
    }, 3000);
  });
} finally {
  await vite.close();
}
