# Identities

Use **Identities** in the Desktop sidebar to create a reusable set of instructions and reference resources. The editor supports `AGENTS.md`, files, site links and documentation. The picker beside the prompt sets the Identity for that chat only. Select **Default Dial** to use no Identity. Desktop remembers the choice across reopening and restarts; it does not carry it to new chats.

Companion uses the Identity selected for its own chat on send, retry, and live voice. Its built-in instructions and project briefing still apply; the selected Identity adds its `AGENTS.md` and references. With no selection or **Default Dial**, Companion uses its built-in Identity alone.

**Agents locked** is on by default so only you can change Identities or which one a chat uses. The setting is shared by all projects and survives a restart. Click it to unlock or lock agent changes again. This never prevents you from managing Identities yourself. When locked, approving an agent tool call does not unlock anything: Desktop refuses the mutation and tells the agent why.

With a compatible engine and the lock off, an agent can use the Desktop host tools to create or duplicate Identities, edit metadata or `AGENTS.md`, and add, update or remove reference files, links and docs. Agent files are supplied inline; the agent tool cannot open arbitrary paths through Desktop. Adding a link stores its URL and metadata; you can fetch the page in the editor. Agent tools use Dial’s normal approval flow. `identity_delete` is separate from the management tool and is for an explicit request to delete a specific Identity. Desktop asks you to confirm the named Identity before removing it, even if your engine approval settings would allow the tool automatically. An agent cannot edit or delete an Identity selected in another chat; it can duplicate it instead.

The deletion confirmation appears inside Dial. Cancel or press Escape to keep the Identity and its resources.

Desktop labels agent edits **Changed by agent**. An agent can switch only its calling chat, and the composer’s Identity picker marks that change. The new choice takes effect on the next request, not on the reply already being generated.
