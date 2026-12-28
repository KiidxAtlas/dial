// `dial://` links (`links.rs` checks and queues them). Any web page can open one, so each asks first
// and none sends a message.

export type DialLink =
  | { kind: "show" }
  | { kind: "open"; path: string }
  | { kind: "prompt"; text: string }
  | { kind: "invalid"; reason: string };

export interface LinkActions {
  take: () => Promise<DialLink[]>;
  /** Resolves once the window can ask: loaded, with no other question open. */
  ready: () => Promise<void>;
  ask: (message: string, options: { title: string; okLabel: string }) => Promise<boolean>;
  hasProject: () => boolean;
  open: (path: string) => unknown;
  addToPrompt: (text: string) => void;
  toast: (text: string) => void;
}

/** A function that handles every waiting link, one question at a time, however often it is called. */
export function linkFollower(actions: LinkActions): () => Promise<void> {
  let last = Promise.resolve();
  const follow = async (link: DialLink) => {
    if (link.kind === "show") return;
    await actions.ready();
    if (link.kind === "invalid") return actions.toast(`Dial could not use that link: ${link.reason}.`);
    if (link.kind === "open") {
      const yes = await actions.ask(`A link wants to open this folder as a project:\n\n${link.path}\n\nOnly continue if you trust where the link came from.`,
        { title: "Open this project?", okLabel: "Open project" });
      if (yes) await actions.open(link.path);
      return;
    }
    if (!actions.hasProject()) return actions.toast("That link adds text to a chat. Open a project, then use the link again.");
    const yes = await actions.ask(`A link wants to add this text to your message. Nothing is sent until you send it.\n\n${link.text}`,
      { title: "Add this text?", okLabel: "Add to message" });
    if (yes) actions.addToPrompt(link.text);
  };
  return () => (last = last.then(async () => {
    for (const link of await actions.take()) await follow(link);
  }).catch((error) => actions.toast(`Dial could not use that link: ${error}`)));
}
