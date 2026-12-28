// Offered right after Desktop installs its own engine, so `dial` works in a terminal without a
// separate trip to Settings › Health & setup (which keeps the full controls).
import { ask } from "./confirmation";
import { setupApi, showToast, type CliLink } from "./bridge";

/** What accepting would change, or `null` when there is nothing to offer: `dial` already works,
 *  another install owns the name, or Desktop's command only needs a new terminal. */
export function terminalOffer(link: CliLink): { profile: string; line: string } | "link" | null {
  if (link.linked || link.managed || link.blocked || link.other) return null;
  return link.onPath || !link.shell || link.shell.present ? "link" : link.shell;
}

export async function offerTerminalCommand() {
  // The engine is installed either way; Health & setup reports a status that cannot be read.
  const link = await setupApi.cliLink().catch(() => null);
  const offer = link && terminalOffer(link);
  if (!link || !offer) return;
  const profile = offer === "link" ? "" : `\n\nIt also adds this line to the end of ${offer.profile}, so new terminals find the command:\n\n${offer.line}`;
  const ok = await ask(`Add a dial command at ${link.link} that runs the engine you just installed?${profile}`, {
    title: "Use dial in your terminal too?", kind: "info", okLabel: "Add command", cancelLabel: "Not now",
  }).catch(() => false);
  if (!ok) return;
  try {
    let now = await setupApi.setCliLink(false);
    if (offer !== "link") now = await setupApi.addCliPath();
    showToast(now.onPath || now.shell?.present
      ? "Added. Open a new terminal to use dial."
      : `Added at ${now.link}, but that folder is not on your PATH yet. See Settings › Health & setup.`);
  } catch (error) {
    showToast(`Could not add the dial command: ${String(error)}`);
  }
}
