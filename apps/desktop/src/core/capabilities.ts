// Unified host capability state for Dial Desktop, backed by the Engine's
// `platform_capabilities` RPC and typed directly from `@kiidxatlas/dial-protocol`.

import { ref } from "vue";
import type { PlatformCapabilities } from "@kiidxatlas/dial-protocol";
import { tryEngine } from "../engineTools";

export type { PlatformCapabilities };

export const capabilities = ref<PlatformCapabilities | null>(null);

/** Refresh host capabilities from the live engine (merging Desktop WebView capture support). */
export async function loadPlatformCapabilities(): Promise<PlatformCapabilities | null> {
  const probed = await tryEngine<PlatformCapabilities>("platform_capabilities");
  if (!probed) return capabilities.value;
  const webviewBackend =
    probed.os === "macos" ? "wkwebview"
    : probed.os === "windows" ? "webview2"
    : "webkitgtk";
  capabilities.value = {
    ...probed,
    webview_capture: { state: "available", backend: webviewBackend },
  };
  return capabilities.value;
}
