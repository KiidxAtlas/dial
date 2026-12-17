import type { Attachment, Entry, Snapshot } from './types';
import { shallowReactive, shallowRef } from 'vue';

type UserEntry = Extract<Entry, { kind: 'user' }>;
type Scope = { workspaceRoot: string; sessionId: string | null; engineId?: Snapshot['engineId'] };
type ImagePreview = { name: string; url: string };
type Receipt = { scope: Scope; index: number; row?: UserEntry; wireText?: string; text: string; attachments: Attachment[] };
const previewPrefix = /^data:image\/(?:png|jpeg|gif|webp);base64,/i;

/** Chosen images already have a full data URL from the native picker. Restore those bytes,
 * not a mutable path that may point at a different image by the time the user resends. */
function restoreAttachment(file: Attachment): Attachment {
  const match = file.path && file.url?.match(previewPrefix);
  return match ? { ...file, path: null, data: file.url!.slice(match[0].length) } : { ...file };
}

/** Keep previews on acknowledged rows of the live transcript, and keep the last submission for
 *  editing. Never reconstruct attachments from paths or match them to replayed messages. */
export class LastSubmission {
  // Track receipt and row/ack changes without proxying the transcript row or image bytes.
  private readonly state = shallowReactive<{ recent?: Receipt }>({});
  private readonly previews = shallowRef(shallowReactive(new WeakMap<UserEntry, ImagePreview[]>()));
  private visibleScope?: Scope;

  private sameTranscript(scope: Scope, snap: Snapshot) {
    return snap.workspace?.root === scope.workspaceRoot && snap.engineId === scope.engineId &&
      (snap.sessionId === scope.sessionId || (scope.sessionId === null && scope.engineId != null)) &&
      !snap.historyLoading && snap.connection.state === 'live';
  }

  private remember(r: Receipt) {
    const row = r.row;
    if (!row?.images || row.text !== r.wireText) return;
    const images = r.attachments.flatMap(({ name, url }) => url && previewPrefix.test(url) ? [{ name, url }] : []);
    if (images.length) this.previews.value.set(row, images);
  }

  start(snap: Snapshot | null, scope: Scope, text: string, attachments: Attachment[]) {
    this.state.recent = undefined;
    if (!attachments.length || !snap || snap.sessionId !== scope.sessionId || !this.sameTranscript(scope, snap)) return;
    this.visibleScope = scope;
    const receipt = this.state.recent = shallowReactive<Receipt>({ scope, index: snap.entries.length, text, attachments: attachments.slice() });
    return (wireText?: string) => {
      if (this.state.recent !== receipt) return;
      if (wireText === undefined) this.state.recent = undefined;
      else {
        receipt.wireText = wireText;
        this.remember(receipt);
      }
    };
  }

  observe(snap: Snapshot) {
    if (this.visibleScope) {
      if (!this.sameTranscript(this.visibleScope, snap)) {
        this.previews.value = shallowReactive(new WeakMap<UserEntry, ImagePreview[]>());
        this.visibleScope = undefined;
      } else if (this.visibleScope.sessionId !== snap.sessionId) {
        this.visibleScope = { ...this.visibleScope, sessionId: snap.sessionId };
      }
    }
    const r = this.state.recent;
    if (!r) return;
    const row = snap.entries[r.index];
    if (!this.sameTranscript(r.scope, snap) || snap.entries.length < r.index ||
        (r.row && r.row !== row) || (row && row.kind !== 'user')) {
      this.state.recent = undefined;
      return;
    }
    if (r.scope.sessionId !== snap.sessionId) r.scope = { ...r.scope, sessionId: snap.sessionId };
    if (!r.row && row?.kind === 'user') {
      r.row = row;
      this.remember(r);
    }
  }

  private match(row: UserEntry) {
    const r = this.state.recent;
    return r?.row === row && r.wireText === row.text ? r : undefined;
  }

  imagesFor(row: UserEntry): readonly ImagePreview[] {
    return this.previews.value.get(row) ?? [];
  }

  forRow(row: UserEntry) {
    const r = this.match(row);
    if (!r) return;
    // Selected documents don't have preview bytes. The displayed prompt already points at
    // their private staged copies; keep those references rather than reopening the originals.
    if (r.attachments.some(file => file.path && !file.url)) {
      return { text: row.text, attachments: row.images ? r.attachments.filter(file => file.url).map(restoreAttachment) : [] };
    }
    return { text: r.text, attachments: r.attachments.map(restoreAttachment) };
  }
}
