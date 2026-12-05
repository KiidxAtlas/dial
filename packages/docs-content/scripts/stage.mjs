import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const pkgRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = path.resolve(pkgRoot, "..", "..");
const stagedRoot = path.join(pkgRoot, "staged");

fs.mkdirSync(path.join(stagedRoot, "installers"), { recursive: true });
fs.copyFileSync(path.join(repoRoot, "infra/release/keys.json"), path.join(stagedRoot, "keys.json"));
fs.copyFileSync(
  path.join(repoRoot, "infra/release/installers/install-all.sh"),
  path.join(stagedRoot, "installers/install-all.sh"),
);
fs.copyFileSync(
  path.join(repoRoot, "infra/release/installers/install-all.ps1"),
  path.join(stagedRoot, "installers/install-all.ps1"),
);
console.log("staged @kiidxatlas/dial-docs-content from infra/release/");
