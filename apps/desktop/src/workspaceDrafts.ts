// Persistent workspace-level inline editor drafts.
//
// Drafts are keyed by `(workspaceRoot, relativePath)` so switching files, switching
// inspector panels, or unmounting FilesPane never silently drops unsaved edits or
// loses the original baseline SHA-256 conflict guard.
import { EDITOR_DRAFTS, localKeys, readLocal, writeEditorDrafts } from './localPrompts.ts';
import { isProjectRelativePath } from './paths.ts';

export interface FileDraft {
  root: string;
  path: string;
  /** Latest edited buffer text. */
  text: string;
  /** Not persisted. Only a matching read can supply the original baseline. */
  baseText: string | null;
  /** Original disk SHA-256 when editing began; preserved for optimistic save conflict checks. */
  baseSha256?: string;
}

export function draftKey(root: string, path: string): string {
  return `${root}\0${path}`;
}

/** Paths from the workspace API use forward slashes on every platform. */
export function renamedPath(path: string, from: string, to: string): string {
  return path === from || path.startsWith(`${from}/`) ? to + path.slice(from.length) : path;
}

type Recovery = Omit<FileDraft, 'baseText'>;

export function validRecovery(value: unknown, root: string, path: string): value is Recovery {
  const draft = value as Partial<Recovery> | null;
  return !!root && !root.includes('\0') && isProjectRelativePath(path) &&
    draft?.root === root && draft.path === path && typeof draft.text === 'string' &&
    draft.text.length <= 512 * 1024 && typeof draft.baseSha256 === 'string' && /^[a-f0-9]{64}$/.test(draft.baseSha256);
}

export class DraftStore {
  readonly entries = new Map<string, FileDraft>();
  readonly pending = new Map<string, Promise<void>>();
  private readonly cold = new Set<string>();
  private indexed?: Promise<void>;
  private readonly changed = new Set<string>();
  private timer?: ReturnType<typeof setTimeout>;
  private committed = Promise.resolve();
  private warn?: () => void;

  /** Index paths without reading the contents of other projects. */
  enableRecovery(warn: () => void) {
    this.warn = warn;
    this.indexed ??= localKeys(EDITOR_DRAFTS).then(keys => {
      for (const key of keys) if (typeof key === 'string') this.cold.add(key);
    }).catch(warn);
  }

  async restore(root: string, path: string) {
    await this.indexed;
    const key = draftKey(root, path);
    if (!this.cold.has(key)) return;
    try {
      const saved = await readLocal(EDITOR_DRAFTS, key);
      if (!this.cold.delete(key) || this.entries.has(key) || saved === undefined) return;
      if (!validRecovery(saved, root, path)) return this.warn?.();
      this.entries.set(key, { root, path, text: saved.text, baseSha256: saved.baseSha256, baseText: null });
    } catch { this.warn?.(); }
  }

  /** A crash may follow a successful workspace write but precede local cleanup. */
  reconcile(root: string, file: { path: string; text: string | null; sha256?: string; truncated: boolean }) {
    const draft = this.get(root, file.path);
    if (!draft || file.text === null || file.truncated || this.isSaving(root, file.path)) return;
    if (draft.text === file.text) this.clear(root, file.path);
    else if (draft.baseSha256 === file.sha256) draft.baseText = file.text;
  }

  private queue(key: string, immediate = false) {
    if (!this.warn) return;
    this.cold.delete(key);
    this.changed.add(key);
    // Checkpoint the first edit immediately, then at most once per interval,
    // even during continuous typing. Only snapshot text when starting a write.
    if (immediate) this.flush();
    else if (this.timer === undefined) this.checkpoint();
  }

  private checkpoint() {
    this.flush();
    this.timer = setTimeout(() => {
      this.timer = undefined;
      if (this.changed.size) this.checkpoint();
    }, 200);
  }

  /** Submit the latest buffers together. IndexedDB orders overlapping writes by
   * transaction creation; awaiting the last commit also waits for earlier ones. */
  flush(): Promise<void> {
    clearTimeout(this.timer);
    this.timer = undefined;
    if (!this.warn || !this.changed.size) return this.committed;
    const records = new Map<string, Recovery | undefined>();
    for (const key of this.changed) {
      const draft = this.entries.get(key);
      if (!draft) records.set(key, undefined);
      else if (validRecovery(draft, draft.root, draft.path)) {
        const { root, path, text, baseSha256 } = draft;
        records.set(key, { root, path, text, baseSha256 });
      } else this.warn();
    }
    this.changed.clear();
    if (records.size) this.committed = writeEditorDrafts(records).catch(this.warn);
    return this.committed;
  }

  isSaving(root: string, path: string): boolean {
    return this.pending.has(draftKey(root, path));
  }

  /** A remounted editor should not read a stale baseline mid-save. */
  pendingSave(root: string, path: string): Promise<void> | undefined {
    return this.pending.get(draftKey(root, path));
  }

  /** Save a snapshot, not the live buffer. A later edit (even undo to the old base)
   * must remain a draft against the bytes and conflict guard returned by this write. */
  async save<T extends { text: string | null; sha256?: string }>(
    root: string, path: string, write: (snapshot: FileDraft) => Promise<T>,
  ): Promise<T> {
    const snapshot = this.get(root, path);
    const key = draftKey(root, path);
    if (!snapshot || snapshot.baseText === null || this.pending.has(key)) throw new Error("No draft available to save");
    const writing = write(snapshot);
    this.pending.set(key, writing.then(() => {}, () => {}));
    try {
      const updated = await writing;
      const latest = this.get(root, path);
      if (latest) {
        this.set({ ...latest, baseText: updated.text ?? snapshot.text, baseSha256: updated.sha256 });
      }
      return updated;
    } finally {
      this.pending.delete(key);
      const latest = this.get(root, path);
      if (latest && latest.text === latest.baseText) this.clear(root, path);
      else this.flush();
    }
  }

  get(root: string, path: string): FileDraft | undefined {
    return this.entries.get(draftKey(root, path));
  }

  has(root: string, path: string): boolean {
    return this.entries.has(draftKey(root, path));
  }

  isDirty(root: string, path: string): boolean {
    const draft = this.get(root, path);
    return draft ? draft.text !== draft.baseText : this.cold.has(draftKey(root, path));
  }

  /** Store or update a draft. If `text === baseText`, cleans up the entry so unmodified buffers don't linger. */
  set(draft: FileDraft): void {
    const key = draftKey(draft.root, draft.path);
    if (draft.text === draft.baseText && !this.pending.has(key)) {
      this.clear(draft.root, draft.path);
      return;
    }
    this.entries.set(key, { ...draft });
    this.queue(key);
  }

  /** Update only the text of an existing draft (or create it using the provided baseline). */
  update(root: string, path: string, text: string, baseText: string, baseSha256?: string): void {
    const existing = this.get(root, path);
    const resolvedBaseText = existing ? existing.baseText : baseText;
    const resolvedSha = existing ? existing.baseSha256 : baseSha256;
    this.set({
      root,
      path,
      text,
      baseText: resolvedBaseText,
      baseSha256: resolvedSha,
    });
  }

  clear(root: string, path: string): boolean {
    const key = draftKey(root, path);
    const removed = this.entries.delete(key);
    this.queue(key, true);
    return removed;
  }

  /** Load only the affected subtree before asking the backend to move it. */
  async prepareRename(root: string, from: string, to: string) {
    await this.indexed;
    const source = draftKey(root, from);
    const paths = [...this.cold].filter(key => key === source || key.startsWith(`${source}/`))
      .map(key => key.slice(root.length + 1));
    await Promise.all(paths.map(path => this.restore(root, path)));
    for (const path of paths) {
      if (!this.has(root, path)) throw new Error(`Could not recover draft for ${path}`);
    }
    for (const draft of this.entries.values()) {
      if (draft.root !== root) continue;
      const target = renamedPath(draft.path, from, to);
      if (target === draft.path) continue;
      if (this.isSaving(root, draft.path)) throw new Error(`Wait for ${draft.path} to finish saving`);
      if (this.warn && !validRecovery({ ...draft, path: target }, root, target)) {
        throw new Error(`Save your changes to ${draft.path} before renaming`);
      }
      if (this.isDirty(root, target)) throw new Error(`Unsaved draft already exists at ${target}`);
    }
  }

  /** Move the latest buffers, including edits made while the rename was in flight. */
  rename(root: string, from: string, to: string): void {
    for (const [key, draft] of [...this.entries]) {
      if (draft.root !== root) continue;
      const path = renamedPath(draft.path, from, to);
      if (path === draft.path) continue;
      const target = draftKey(root, path);
      // The backend may normalize the destination. Keep both originals rather
      // than overwriting an unrelated draft at the resolved path.
      if (this.isDirty(root, path)) {
        this.warn?.();
        continue;
      }
      this.entries.delete(key);
      this.entries.set(target, { ...draft, path });
      if (this.warn) {
        this.changed.add(key);
        this.changed.add(target);
      }
    }
    this.flush();
  }

  /** Return all paths with unsaved drafts in `root`. */
  dirtyPaths(root: string): string[] {
    const out: string[] = [];
    for (const draft of this.entries.values()) {
      if (draft.root === root && draft.text !== draft.baseText) {
        out.push(draft.path);
      }
    }
    return out;
  }

  count(root: string): number {
    let n = 0;
    for (const draft of this.entries.values()) {
      if (draft.root === root && draft.text !== draft.baseText) n++;
    }
    return n;
  }
}
