import "./webviewCompat";
import { createApp } from "vue";
import App from "./App.vue";
import { connect, files, openExternal, showToast, snapshot } from "./bridge";
import { startAppearance } from "./appearance";
import { openInBrowser, openFileReference, previewUrlsIn } from "./workspace";
import { IMAGE_EXT, isAbsolutePath, viewImage } from "./imageViewer";
import { externalFileLink, projectFileLink } from "./paths";
import { startNotifications } from "./notifications";
import { startTypes } from "./savedTypes";
import { installLegacyKeyGuard } from "./macKeys";
import { installTextInputDefaults } from "./textInputs";
import { installAgentDesktop } from "./agentDesktop";
// Bundled faces (the CSP allows only self-hosted fonts): Space Grotesk for the UI, Space Mono for labels.
import "@fontsource-variable/space-grotesk/wght.css";
import "@fontsource/space-mono/400.css";
import "@fontsource/space-mono/700.css";
import "./styles.css";
// The shared s-* controls. Settings loads on first open, but the Changes panel, the context
// meter and the activity list use these classes from the start.
import "./components/settings/settings.css";

installLegacyKeyGuard();
installTextInputDefaults();
startAppearance();
installAgentDesktop();
createApp(App).mount("#app");

void connect();
startNotifications().catch((error) => showToast(`Could not initialize notifications: ${error}`));
startTypes().catch((error) => showToast(`Could not load your types: ${error}`));

// Web links open in the browser: this computer's (a dev server) in the Browser panel, others in
// the system browser. Image files open in the image viewer; other project file links in the Files
// panel. Nothing navigates the app window. Captured, and the same with ⌥/⌘/⇧ held: WebKit would
// otherwise download an ⌥-clicked link or open a ⇧-clicked one in a new window.
document.addEventListener(
  "click",
  (event) => {
    const link = (event.target as Element | null)?.closest?.("a[href]");
    if (!link) return;
    event.preventDefault();
    const href = link.getAttribute("href") ?? "";
    const image = link.getAttribute("data-image-path");
    if (image) return viewImage(image);
    if (/^https?:/i.test(href) && previewUrlsIn(href).length && !(event.metaKey || event.ctrlKey)) openInBrowser(href);
    else if (/^(https?|mailto):/i.test(href)) openExternal(href);
    else openProjectFile(href, link instanceof HTMLElement ? link : undefined);
  },
  true,
);

/** `src/app.ts#L12`, an absolute path, or a local `file:` URL (inside or outside the project). */
function openProjectFile(href: string, source?: HTMLElement) {
  const root = snapshot.value?.workspace?.root;
  try {
    const file = (root ? projectFileLink(root, href) : null) ?? externalFileLink(href);
    if (!file) return;
    if (IMAGE_EXT.test(file.path)) viewImage(file.path);
    else if (isAbsolutePath(file.path) || !root) void files.openExternalFile(file.path, file.lines?.start);
    else void openFileReference(root, file.path, file.lines, source);
  } catch {
    return showToast(`Could not open ${href}`);
  }
}

/** Tab-separated, so a copied table pastes into spreadsheets as cells. */
function tableText(table: HTMLTableElement) {
  return Array.from(table.rows, row => Array.from(row.cells, cell => (cell.textContent ?? '').trim().replace(/\s+/g, ' ')).join('\t')).join('\n');
}

// Copy buttons in rendered code blocks and tables.
document.addEventListener("click", (event) => {
  const button = (event.target as Element | null)?.closest?.("[data-copy]");
  if (!(button instanceof HTMLElement)) return;
  const table = button.closest(".table-block")?.querySelector("table");
  const code = table ? tableText(table) : button.closest(".code-block")?.querySelector("pre")?.textContent ?? "";
  navigator.clipboard.writeText(code).then(
    () => {
      button.textContent = "✓ Copied";
      button.classList.add("copied");
      setTimeout(() => {
        button.textContent = "Copy";
        button.classList.remove("copied");
      }, 1400);
    },
    () => showToast("Could not copy to the clipboard"),
  );
});
