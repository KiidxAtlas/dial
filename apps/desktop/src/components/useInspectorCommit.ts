import { ref, watch, type Ref } from "vue";
import type { OpenSnapshot } from "../types";
import { showToast } from "../bridge";
import { workspaceGitApi, type CommitReview } from "../workspaceGitApi";
import { needsGitIdentity, paneErrorText } from "../paneErrors";

/** Keep the draft across panel switches, but invalidate confirmation when its context changes. */
export function useInspectorCommit(
  props: { snap: OpenSnapshot; active: boolean },
  gitBusy: Ref<boolean>,
  staged: Readonly<Ref<number>>,
  loadGit: () => Promise<void>,
) {
  const commitMessage = ref("");
  const review = ref<CommitReview | null>(null);
  let reviewRevision = 0;
  function dismissReview() {
    reviewRevision++;
    review.value = null;
  }
  watch([() => props.snap.workspace.root, () => props.snap.sessionId, commitMessage, () => props.active], dismissReview, { flush: "sync" });
  watch(() => props.snap.workspace.root, () => { commitMessage.value = ""; author.value = null; });

  /** Read the entire index, including paths untouched by this session. Confirmation is separate. */
  async function reviewStaged() {
    if (gitBusy.value || !commitMessage.value.trim()) return;
    const root = props.snap.workspace.root, revision = ++reviewRevision;
    gitBusy.value = true;
    try {
      const result = await workspaceGitApi.review(root);
      if (revision === reviewRevision) review.value = result;
    } catch (e) {
      if (revision === reviewRevision) showToast(paneErrorText(e));
    } finally {
      gitBusy.value = false;
    }
  }

  async function commitStaged() {
    const reviewed = review.value;
    if (gitBusy.value || !reviewed || !commitMessage.value.trim()) return;
    const root = props.snap.workspace.root, message = commitMessage.value;
    gitBusy.value = true;
    try {
      const sha = await workspaceGitApi.commit(message, root, reviewed);
      if (root === props.snap.workspace.root && commitMessage.value === message) commitMessage.value = "";
      showToast(`Committed ${sha}`);
    } catch (e) {
      if (needsGitIdentity(e)) void askAuthor(root);
      else showToast(paneErrorText(e));
    } finally {
      dismissReview();
      gitBusy.value = false;
      if (root === props.snap.workspace.root) await loadGit();
    }
  }

  /** Fill the message box with the engine's message for what is staged (`dial commit --dry-run`). */
  const writing = ref(false);
  const aiWarning = ref("");
  watch(commitMessage, () => { if (!writing.value) aiWarning.value = ""; });
  async function writeMessage() {
    if (writing.value || gitBusy.value || !staged.value) return;
    const root = props.snap.workspace.root;
    writing.value = true;
    try {
      const preview = await workspaceGitApi.aiMessage(root);
      if (root !== props.snap.workspace.root) return;
      const written = commitMessage.value;
      commitMessage.value = preview.message;
      aiWarning.value = preview.warning ?? "";
      if (written.trim() && written !== preview.message) {
        showToast("Replaced the message you wrote", { action: { label: "Undo", run: () => restoreMessage(root, written, preview.message) } });
      }
    } catch (e) {
      showToast(`Could not write a message: ${paneErrorText(e)}`);
    } finally {
      writing.value = false;
    }
  }

  /** Undo only the replacement itself: never overwrite later edits or another project's message. */
  function restoreMessage(root: string, written: string, replacement: string) {
    if (root !== props.snap.workspace.root || commitMessage.value !== replacement) {
      return showToast("The message changed, so yours was not put back.");
    }
    commitMessage.value = written;
  }

  /** Git refused a commit for want of an author: asked for under the message, then commit again. */
  const author = ref<{ name: string; email: string; everywhere: boolean; saving: boolean; error: string } | null>(null);
  async function askAuthor(root: string) {
    const known = await workspaceGitApi.identity(root).catch(() => ({ name: "", email: "" }));
    if (root === props.snap.workspace.root) author.value = { ...known, everywhere: true, saving: false, error: "" };
  }
  async function saveAuthor() {
    const form = author.value, root = props.snap.workspace.root;
    if (!form || form.saving || !form.name.trim() || !form.email.trim()) return;
    form.saving = true;
    form.error = "";
    try {
      const saved = await workspaceGitApi.setIdentity(form.name, form.email, form.everywhere, root);
      if (author.value === form) author.value = null;
      showToast(`Commits are now recorded as ${saved.name} <${saved.email}>. Review and commit again.`);
    } catch (e) {
      form.error = String(e).replace(/^Error:\s*/, "");
    } finally {
      form.saving = false;
    }
  }

  return {
    commitMessage, review, dismissReview, reviewStaged, commitStaged,
    writing, aiWarning, writeMessage, author, saveAuthor,
  };
}
