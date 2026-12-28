import { ref, watch, type ComputedRef } from "vue";
import { chatFolders, fileChats, reorderChatFolder } from "../chatFolders";
import { changeChatFolders } from "../sessionActions";
import type { Session, Workspace } from "../types";
import { ui } from "../ui";

// Use pointer capture for in-app moves, leaving the native file-drop bridge alone.
type DragItem = { kind: 'chat'; title: string; ids: string[]; canUnfile: boolean } | { kind: 'folder'; title: string; id: string };
type DropTarget = { id: string; side: 'inside' | 'before' | 'after' } | { id?: never; side: 'unfile' };

export function useSidebarDrag(
  project: ComputedRef<Workspace>, sessions: ComputedRef<Session[]>, pickedSessions: ComputedRef<Session[]>,
) {
  const dragGhost = ref<{ x: number; y: number; item: DragItem } | null>(null);
  const dropTarget = ref<DropTarget | null>(null);
  let sidebarDrag: { pointer: number; x: number; y: number; root: string; item: DragItem; origin: Element } | null = null;
  let suppressDragClick = false;

  function startDrag(event: PointerEvent, item: DragItem) {
    if (!event.isPrimary || event.button !== 0 || event.pointerType === 'touch' ||
        (event.target as Element).closest('.row-btn, input')) return;
    sidebarDrag = { pointer: event.pointerId, x: event.clientX, y: event.clientY, root: project.value.root, item, origin: event.target as Element };
  }

  function startChatDrag(event: PointerEvent, session: Session) {
    const ids = ui.picked.has(session.id) ? pickedSessions.value.map(s => s.id) : [session.id];
    const canUnfile = chatFolders(project.value.root).some(folder => folder.sessions.some(id => ids.includes(id)));
    startDrag(event, { kind: 'chat', title: session.title || 'Untitled session', ids, canUnfile });
  }

  function targetAtPointer(event: PointerEvent, item: DragItem, hit = document.elementFromPoint(event.clientX, event.clientY)): DropTarget | null {
    if (!hit || !(event.currentTarget as HTMLElement).contains(hit)) return null;
    const group = hit.closest<HTMLElement>('[data-chat-folder]');
    const id = group?.dataset.chatFolder;
    if (item.kind === 'chat') {
      if (id) return { id, side: 'inside' };
      if (item.canUnfile && hit.closest('[data-unfile-drop]') && !hit.closest('.search-all')) return { side: 'unfile' };
      return null;
    }
    if (!group || !id || item.id === id) return null;
    const box = group.getBoundingClientRect();
    return { id, side: event.clientY < box.top + box.height / 2 ? 'before' : 'after' };
  }

  function trackDrag(event: PointerEvent) {
    const drag = sidebarDrag;
    if (!drag || drag.pointer !== event.pointerId) return;
    if (drag.root !== project.value.root || !(event.buttons & 1)) return clearDrag();
    if (!dragGhost.value) {
      if (Math.hypot(event.clientX - drag.x, event.clientY - drag.y) < 5) return;
      (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    }
    dragGhost.value = { x: event.clientX, y: event.clientY, item: drag.item };
    dropTarget.value = targetAtPointer(event, drag.item);
  }

  function clearDrag(event?: PointerEvent) {
    if (event && sidebarDrag?.pointer !== event.pointerId) return;
    sidebarDrag = null;
    dragGhost.value = null;
    dropTarget.value = null;
  }
  watch(() => project.value.root, () => clearDrag());

  function finishDrag(event: PointerEvent) {
    const drag = sidebarDrag;
    if (!drag || drag.pointer !== event.pointerId) return;
    const moved = !!dragGhost.value;
    clearDrag();
    // Deliver the click here when the browser will not. Past the drag threshold, pointer capture
    // sends it to the sidebar; it still counts if it lands on the row it began on. Without a drag,
    // the list can move or redraw under a still pointer (another chat starts or finishes), so the
    // release misses the pressed row and no click reaches it.
    const hit = document.elementFromPoint(event.clientX, event.clientY);
    const row = drag.origin.closest('.folder-toggle, .session');
    const onRow = !!hit && !!row?.contains(hit);
    suppressDragClick = moved;
    if (row?.isConnected && (moved ? onRow : !onRow)) {
      suppressDragClick = false;
      row.dispatchEvent(new MouseEvent('click', {
        bubbles: true, cancelable: true, detail: 1, button: 0, clientX: event.clientX, clientY: event.clientY,
        shiftKey: event.shiftKey, ctrlKey: event.ctrlKey, metaKey: event.metaKey, altKey: event.altKey,
      }));
      suppressDragClick = true;
      return;
    }
    const target = moved ? targetAtPointer(event, drag.item, hit) : null;
    if (!target || drag.root !== project.value.root) return;
    const { item, root } = drag;
    if (item.kind === 'folder') {
      const { id, side } = target;
      if (side === 'before' || side === 'after') changeChatFolders(() => reorderChatFolder(root, item.id, id, side));
    } else {
      const ids = item.ids.filter(id => sessions.value.some(s => s.id === id));
      if (ids.length) changeChatFolders(() => fileChats(root, ids, target.id));
    }
  }

  function stopDragClick(event: MouseEvent) {
    if (!suppressDragClick || event.detail === 0) return;
    suppressDragClick = false;
    event.preventDefault();
    event.stopPropagation();
  }

  return {
    dragGhost, dropTarget, startDrag, startChatDrag, trackDrag, finishDrag, clearDrag, stopDragClick,
    resetDragClick: () => { suppressDragClick = false; },
  };
}
