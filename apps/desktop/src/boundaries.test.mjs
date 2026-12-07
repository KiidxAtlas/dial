// Architectural boundary checks for Dial Desktop's frontend (`apps/desktop/src/`).
// Prevents duplicated theme/background assets, legacy `collab` widget drift, and cross-feature
// internal imports.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const SRC_DIR = path.dirname(fileURLToPath(import.meta.url));
const DESKTOP_ROOT = path.resolve(SRC_DIR, "..");

function walk(dir, out = []) {
  if (!fs.existsSync(dir)) return out;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) walk(full, out);
    else if (/\.(ts|mts|js|mjs|vue|css)$/.test(entry.name)) out.push(full);
  }
  return out;
}

function importsIn(file) {
  const text = fs.readFileSync(file, "utf8");
  return [...text.matchAll(/(?:import|export)\s+(?:type\s+)?[\s\S]*?from\s+["']([^"']+)["']/g)].map(
    (m) => m[1],
  );
}

test("shared backgrounds and palettes live in @kiidxatlas/dial-* packages, never copied locally", () => {
  const forbiddenLocalFiles = [
    "asciiBackgrounds.ts",
    "orbitalEarth.ts",
    "nightExpress.ts",
    "crabBeach.ts",
    "cloudprint.ts",
    "flowlineLibrary.ts",
    "koiPond.ts",
    "palettes.css",
  ];
  for (const name of forbiddenLocalFiles) {
    assert.equal(
      fs.existsSync(path.join(SRC_DIR, name)),
      false,
      `apps/desktop/src/${name} must live in packages/{backgrounds,design-system}`,
    );
  }
});

test("Desktop companion widget uses companion naming and lives under src/features/companion", () => {
  assert.equal(fs.existsSync(path.join(DESKTOP_ROOT, "collab.html")), false, "collab.html was renamed to companion.html");
  assert.equal(fs.existsSync(path.join(DESKTOP_ROOT, "companion.html")), true, "companion.html must exist");
  assert.equal(fs.existsSync(path.join(SRC_DIR, "collab")), false, "src/collab/ was moved to src/features/companion/");
  assert.equal(fs.existsSync(path.join(SRC_DIR, "features", "companion", "index.ts")), true);
});

test("core/ and shared/ never import from features/, and features do not reach into sibling internals", () => {
  for (const layer of ["core", "shared"]) {
    for (const file of walk(path.join(SRC_DIR, layer))) {
      for (const spec of importsIn(file)) {
        assert.equal(
          spec.includes("/features/") || spec.startsWith("./features"),
          false,
          `${path.relative(SRC_DIR, file)} must not import from features/ (${spec})`,
        );
      }
    }
  }
  const featuresDir = path.join(SRC_DIR, "features");
  if (fs.existsSync(featuresDir)) {
    for (const entry of fs.readdirSync(featuresDir, { withFileTypes: true })) {
      if (!entry.isDirectory()) continue;
      const feature = entry.name;
      for (const file of walk(path.join(featuresDir, feature))) {
        for (const spec of importsIn(file)) {
          const match = spec.match(/features\/([^/]+)\/(.+)$/);
          if (match && match[1] !== feature) {
            assert.fail(
              `${path.relative(SRC_DIR, file)} reaches into sibling feature internals (${spec}); import from its barrel instead`,
            );
          }
        }
      }
    }
  }
});
