import { defineConfig, type Plugin } from "vite";
import vue from "@vitejs/plugin-vue";

/**
 * beautiful-mermaid draws every decision as a square as wide as its label, so one question can
 * stand taller than the rest of a diagram. Size it as a flat rhombus instead: its half-width is
 * the label's plus `MARGIN`, and its half-height is just enough that the label's box fits inside
 * (x/a + y/b ≤ 1). Edges are clipped to the diamond's real shape, so they still meet its sides.
 * The build fails if an update changes the code this replaces.
 */
function flatDecisions(): Plugin {
  const MARGIN = 28;
  const original = `  if (shape === "diamond") {
    const side = Math.max(width, height) + NODE_PADDING.diamondExtra;
    width = side;
    height = side;
  }`;
  const flat = `  if (shape === "diamond") {
    width = metrics.width + ${MARGIN * 2};
    height = Math.max(metrics.height + 44, Math.ceil(metrics.height * width / ${MARGIN * 2}) + 8);
  }`;
  return {
    name: "dial:flat-decisions",
    transform(code, id) {
      if (!/beautiful-mermaid[\\/]dist[\\/]index\.js$/.test(id.split("?")[0])) return;
      if (!code.includes(original)) {
        throw new Error("beautiful-mermaid changed its diamond sizing; update flatDecisions in vite.config.ts");
      }
      return { code: code.replace(original, flat), map: null };
    },
  };
}

/**
 * When a cycle has no natural start, break it in the order the author wrote the nodes. ELK's default
 * picks at random, which can put a state diagram's start below the states it leads to. Plain
 * MODEL_ORDER is wrong here: it also turns around acyclic edges that point to an earlier node.
 */
function readingOrder(): Plugin {
  const original = '"elk.layered.considerModelOrder.strategy": "NODES_AND_EDGES",';
  return {
    name: "dial:reading-order",
    transform(code, id) {
      if (!/beautiful-mermaid[\\/]dist[\\/]index\.js$/.test(id.split("?")[0])) return;
      if (!code.includes(original)) {
        throw new Error("beautiful-mermaid changed its layout options; update readingOrder in vite.config.ts");
      }
      return { code: code.replace(original, `${original}\n      "elk.layered.cycleBreaking.strategy": "GREEDY_MODEL_ORDER",`), map: null };
    },
  };
}

/** Let bars fill more of their band; the default cap leaves a short chart mostly empty. */
function widerBars(): Plugin {
  const original = "maxBarWidth: 40,";
  return {
    name: "dial:wider-bars",
    transform(code, id) {
      if (!/beautiful-mermaid[\\/]dist[\\/]index\.js$/.test(id.split("?")[0])) return;
      if (!code.includes(original)) {
        throw new Error("beautiful-mermaid changed its bar sizing; update widerBars in vite.config.ts");
      }
      return { code: code.replace(original, "maxBarWidth: 88,"), map: null };
    },
  };
}

// Tauri expects a fixed port and loads `dist/` in release builds.
export default defineConfig({
  plugins: [vue(), flatDecisions(), readingOrder(), widerBars(), {
    name: "dial:dev-entry",
    apply: "serve",
    transformIndexHtml: { order: "pre", handler: html => html.replace('src="/src/main.ts"', 'src="/dev/start.js"') },
  }],
  clearScreen: false,
  // Served as source so `flatDecisions` applies in development too; its CommonJS dependencies
  // are still pre-bundled.
  optimizeDeps: {
    // Only the dev server prebundles dependencies. Select the SDK's bridge before the UI
    // imports it; release builds keep the original native SDK and entry point.
    esbuildOptions: { define: {
      "window.__TAURI_INTERNALS__": "window.__dialDevInternals",
      "window.__TAURI_EVENT_PLUGIN_INTERNALS__": "window.__dialDevEventInternals",
    } },
    exclude: ["beautiful-mermaid"],
    include: ["beautiful-mermaid > elkjs/lib/elk.bundled.js", "beautiful-mermaid > entities"],
  },
  server: {
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
  },
  build: {
    // The UI runs in the OS webview, not a bundled Chromium. Also lower dependency syntax.
    target: ["safari13.1", "es2020"],
    rollupOptions: {
      input: {
        main: "index.html",
        companion: "companion.html",
        island: "island.html",
        overlay: "overlay.html",
      },
    },
    chunkSizeWarningLimit: 1500,
  },
});
