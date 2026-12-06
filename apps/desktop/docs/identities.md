# Identities

Use **Identities** in the Desktop sidebar to create a reusable set of instructions and reference resources. Click an Identity row to turn it on for the current chat. Click it again to turn it off and return to **Default Dial**. Click the pencil to edit its `AGENTS.md`, files, site links, or documentation without changing which Identity is active. You can also switch Identities with the picker beside the prompt. Desktop remembers the choice across reopening and restarts; it does not carry it to new chats.

Companion uses the Identity selected for its own chat on send, retry, and live voice. Its built-in instructions and project briefing still apply; the selected Identity adds its `AGENTS.md` and references. With no selection or **Default Dial**, Companion uses its built-in Identity alone.

**Agents locked** is on by default so only you can change Identities or which one a chat uses. The setting is shared by all projects and survives a restart. Click it to unlock or lock agent changes again. This never prevents you from managing Identities yourself. When locked, approving an agent tool call does not unlock anything: Desktop refuses the mutation and tells the agent why.

With a compatible engine and the lock off, an agent can use the Desktop host tools to create or duplicate Identities, edit metadata or `AGENTS.md`, and add, update or remove reference files, links and docs. Agent files are supplied inline; the agent tool cannot open arbitrary paths through Desktop. Adding a link stores its URL and metadata; you can fetch the page in the editor. Agent tools use Dial’s normal approval flow. `identity_delete` is separate from the management tool and is for an explicit request to delete a specific Identity. Desktop asks you to confirm the named Identity before removing it, even if your engine approval settings would allow the tool automatically. An agent cannot edit or delete an Identity selected in another chat; it can duplicate it instead.

The deletion confirmation appears inside Dial. Cancel or press Escape to keep the Identity and its resources.

Desktop labels agent edits **Changed by agent**. An agent can switch only its calling chat, and the composer’s Identity picker marks that change. The new choice takes effect on the next request, not on the reply already being generated.

## Actions

Open an Identity’s pencil editor and choose **Add action**. Give the saved prompt a name, then optionally select **When Identity loads**, enter a repeating interval in minutes, or set both. Existing Stack docs are still available from the editor header.

**Run now** sends the saved prompt in the current regular Desktop chat when that Identity is active and the chat is ready. Load actions run once per activation or when you open a chat with the Identity already selected. Newly enabled load triggers take effect on the next load. Repeating actions count from activation or the last attempt. They wait for the active chat to become ready; missed intervals are not replayed. These actions run only while the Identity is active in the chat on screen and Desktop is open. They use the chat’s normal tool approvals, and require an Identity-compatible engine.

An Identity selected by an agent does not start automatic actions. Switch away and select it yourself to start them.

When **Agents unlocked** is set, `identity_manage` can create, edit and remove manual actions using `save_action` and `remove_action`. An agent cannot configure or change an automatically triggered action. Review any prompt before enabling automatic runs. Duplicating an Identity copies its saved prompts with automatic triggers off.
