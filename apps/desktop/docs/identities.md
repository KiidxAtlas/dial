# Identities

Use **Identities** in the Desktop sidebar to create a reusable set of instructions and reference resources. Click an Identity row to turn it on for the current chat. Click it again to turn it off and return to **Default Dial**. Click the pencil to edit its `AGENTS.md`, files, site links, or documentation without changing which Identity is active. You can also switch Identities with the picker beside the prompt. Desktop remembers the choice across reopening and restarts. New chats start with **Default Dial** unless you start them in a [folder with a default Identity](sessions.md#the-sidebar).

Right-click an Identity, open **More actions → Export Identity…**, use the export button in the pencil editor, or open **Settings → Identities → Export…** and choose where to save the ZIP. It contains the saved definition, actions, instructions, attached files, documentation and link snapshots, but not chats or the project visibility setting. Review the contents before sharing: the archive is not encrypted.

To import a shared Identity ZIP, select **Import Identity** in the sidebar’s **Identities** header or **Settings → Identities → Import Identity…**. Imported Identities keep their saved instructions, files, links, documentation and actions, get a unique ID if one with the same name already exists, appear in all projects by default, and have automatic action triggers turned off until you review and enable them.

Dial asks before removing a document, file, link or action in this editor. When an Identity refreshes, unsaved edits to document fields and file notes stay in place for items that still exist.

In the pencil editor, **Identity title** is the label shown in Dial. Set **Identity name** separately if you want a shorter name to type after `@` or say after “Hey.” Leave the name blank to use the title. Press Enter or leave a field to save. Editing either field does not change which Identity is selected.

In the main Companion chat, click the pencil on the active Identity’s badge to open the same editor.

An Identity switch applies to the next turn, including when the microphone is already listening on a compatible engine. You do not need to stop or restart live voice. Companion uses the Identity selected for its own chat while keeping its workflow and project briefing. With no selection or **Default Dial**, Companion uses its built-in persona. Each reply keeps the Identity from its turn, so switching does not change a reply already in progress or rename earlier replies.

In a regular Desktop chat, start a prompt with `@Atlas, review this change` to use **Atlas** for just that request. Use braces for an exact name, such as `@{Atlas Smith} review this change`. In live voice on a compatible engine, say “Hey Atlas, review this change” while the microphone is already open. If a turn is in progress, speech starting with “Hey” waits for a new turn instead of steering the current one.

Names are matched without regard to case. Without braces, the longest matching name wins; an unknown or ambiguous name keeps the usual Identity. The address stays in the prompt, and neither addressing method changes the picker or starts Identity actions. The next unaddressed request uses the chat’s usual selection.

**Agents locked** is on by default so only you can change Identities or which one a chat uses. The setting is shared by all projects and survives a restart. Click it to unlock or lock agent changes again. This never prevents you from managing Identities yourself. When locked, approving an agent tool call does not unlock anything: Desktop refuses the mutation and tells the agent why.

With a compatible engine and the lock off, an agent can use the Desktop host tools to create or duplicate Identities, edit metadata or `AGENTS.md`, and add, update or remove reference files, links and docs. Agent files are supplied inline; the agent tool cannot open arbitrary paths through Desktop. Adding a link stores its URL and metadata; you can fetch the page in the editor. Agent tools use Dial’s normal approval flow. Edits affect every chat using the Identity without changing which Identity each chat has selected.

`identity_delete` is separate from the management tool and is for an explicit request to delete a specific Identity. Desktop asks you to confirm the named Identity before removing it, even if your engine approval settings would allow the tool automatically. Deleting an Identity returns every chat that selected it to the default, including chats in other projects. Other selections stay unchanged.

The deletion confirmation appears inside Dial. Cancel or press Escape to keep the Identity and its resources.

Desktop labels agent edits **Changed by agent**. An agent can switch only its calling chat, and the composer’s Identity picker marks that change. The new choice takes effect on the next request, not on the reply already being generated.

## Actions

Open an Identity’s pencil editor. In **Actions**, select **+** in **Manual actions** or **Scheduled actions** to open a popup over the Identity editor. Each action has a **Name**, a **Trigger** (when it runs), and an **Instruction** (what the agent does). Drag a manual action into **Scheduled actions**, or select its **Schedule** button, to set an automatic trigger without creating a duplicate. Set the trigger back to **Manual** to move it back.

**Run on start** runs once when you activate the Identity or open a chat with it already selected. Newly enabled start triggers take effect on the next activation. You can combine this with a one-time date and time or a repeating interval. A one-time schedule waits until the date has passed and the Identity is active in a ready chat, then is cleared on the run attempt. Repeats count from activation or the last attempt; missed intervals are not replayed.

**Run now** sends the instruction immediately in a ready chat without clearing a one-time schedule. Automatic actions run only while Desktop is open and the Identity is active in the regular chat on screen. They require an Identity-compatible engine and use the chat’s normal tool approvals.

An Identity selected by an agent does not start automatic actions. Switch away and select it yourself to start them.

When **Agents unlocked** is set, `identity_manage` can create, edit and remove manual actions using `save_action` and `remove_action`. An agent cannot configure or change an automatically triggered action. Review any prompt before enabling automatic runs. Duplicating an Identity copies its saved prompts with automatic triggers off.
