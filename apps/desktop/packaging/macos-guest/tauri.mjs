// Tauri CLI entry (package.json "tauri" script and the umbrella `make gui`). For `tauri build` whose
// target is arm64 macOS (host default or --target aarch64-apple-darwin / universal-apple-darwin) it
// adds src-tauri/tauri.macos-guest.conf.json, which bundles the host helper. `release [build args]`
// is the local build entry: on macOS it signs and verifies the final app bundle and, when
// DIAL_DESKTOP_INSTALL_DIR is set, replaces Dial.app in that directory with the verified bundle.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const here = path.dirname(fileURLToPath(import.meta.url));
const helperConfig = path.join(here, "..", "..", "src-tauri", "tauri.macos-guest.conf.json");
const localRelease = process.argv[2] === "release";
const args = localRelease ? ["build", ...process.argv.slice(3)] : process.argv.slice(2);

function run(command, args, options = {}) {
    const result = spawnSync(command, args, { stdio: "inherit", ...options });
    if (result.error) console.error(`tauri wrapper: ${result.error.message}`);
    if (result.status !== 0) process.exit(result.status ?? 1);
    return result.stdout;
}

function localSigningIdentity(name) {
    if (name === "-") return name;
    const output = run("/usr/bin/security", ["find-identity", "-v", "-p", "codesigning"], {
        encoding: "utf8",
        stdio: ["ignore", "pipe", "inherit"],
    });
    const matches = [...output.matchAll(/^\s*\d+\) ([0-9A-F]{40}) "(.+)"\s*$/gm)]
        .filter(([, hash, commonName]) => commonName === name || hash === name.toUpperCase());
    if (matches.length > 1) {
        console.error("Multiple code-signing identities match the requested identity; set DIAL_LOCAL_SIGNING_IDENTITY to a certificate fingerprint.");
        process.exit(1);
    }
    if (matches.length === 1) return matches[0][1];
    console.warn("No valid code-signing identity matches the requested identity; using ad-hoc signing. macOS permissions may reset after rebuilds. See apps/desktop/README.md for local signing setup.");
    return "-";
}

let target = null;
for (let i = 0; i < args.length; i++) {
    if ((args[i] === "--target" || args[i] === "-t") && i + 1 < args.length) target = args[i + 1];
    else if (args[i].startsWith("--target=")) target = args[i].slice("--target=".length);
}
target ??= process.env.CARGO_BUILD_TARGET || null;
const macRelease = localRelease && process.platform === "darwin" && (!target || target.endsWith("-darwin"));
const env = { ...process.env };
if (macRelease) {
    // Pin the build target so the verification path agrees with Tauri even with Cargo config overrides.
    target ??= process.arch === "arm64" ? "aarch64-apple-darwin" : "x86_64-apple-darwin";
    args.push("--target", target);
    if (!env.APPLE_SIGNING_IDENTITY && !(env.APPLE_CERTIFICATE && env.APPLE_CERTIFICATE_PASSWORD)) {
        env.APPLE_SIGNING_IDENTITY = localSigningIdentity(env.DIAL_LOCAL_SIGNING_IDENTITY || "Dial Local Signing");
    }
}
if (!target && process.platform === "darwin" && process.arch === "arm64") target = "aarch64-apple-darwin";

const bundlesHelper = args[0] === "build" && (target === "aarch64-apple-darwin" || target === "universal-apple-darwin");
const extra = bundlesHelper ? ["--config", helperConfig] : [];
const cli = createRequire(import.meta.url).resolve("@tauri-apps/cli/tauri.js");
run(process.execPath, [cli, ...args, ...extra], { env });

if (macRelease) {
    const metadata = run("cargo", ["metadata", "--no-deps", "--format-version", "1"], {
        cwd: path.dirname(helperConfig),
        stdio: ["ignore", "pipe", "inherit"],
    });
    const { target_directory } = JSON.parse(metadata);
    const app = path.join(target_directory, target, "release", "bundle", "macos", "Dial.app");
    run("/usr/bin/codesign", ["--verify", "--deep", "--strict", app]);
    console.log("Verified signed Dial.app.");
    const installDir = env.DIAL_DESKTOP_INSTALL_DIR;
    if (installDir) {
        // Copy beside the destination, then swap with renames so a failed copy leaves the old app.
        const dest = path.join(installDir, "Dial.app");
        const staged = path.join(installDir, ".Dial.app.new");
        const old = path.join(installDir, ".Dial.app.old");
        for (const leftover of [staged, old]) fs.rmSync(leftover, { recursive: true, force: true });
        run("/usr/bin/ditto", [app, staged]);
        run("/usr/bin/codesign", ["--verify", "--deep", "--strict", staged]);
        if (fs.existsSync(dest)) fs.renameSync(dest, old);
        fs.renameSync(staged, dest);
        fs.rmSync(old, { recursive: true, force: true });
        console.log("Installed Dial.app. Quit and reopen Dial to use it.");
    }
}
