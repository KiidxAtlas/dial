import { computed, nextTick, ref, watch, type ComputedRef } from "vue";
import type { OpenSnapshot, Session } from "../types";
import type { SidebarView } from "../sidebarView";
import { engine, showToast, snapshot } from "../bridge";
import { commandKey, shortcutLabel } from "../keysGuard";
import { focusComposer, openMenu, ui, type MenuItem } from "../ui";
import { dismissSidebarDrawer } from "../workspace";
import { clickKind, pickAfter } from "../picking";
import {
  changeChatFolders, fileChatsItem, goToSession, historyFilter, historyLimit, likelyDuplicates,
  nameChatFolderItem, newChatInFolder, removeChatFolders, sessionItems, type visibleHistory,
} from "../sessionActions";
import { modelShortlist, startWithModel } from "../modelRetry";
import { modelKey } from "../modelPicker";
import { chatFolders, setChatFolderIdentity, setChatFolderModel, toggleChatFolder, type ChatFolder, type FolderModel } from "../chatFolders";
import { identities } from "../identities";

/** The folder's own choice stays listed even when it is no longer among the suggestions. */
function folderModelItems(root: string, folder: ChatFolder): MenuItem[] {
  const chosen = folder.defaultModel;
  const choose = (model?: FolderModel) => changeChatFolders(() => setChatFolderModel(root, folder.id, model));
  const others = modelShortlist(null, 9).filter(m => !chosen || modelKey(m) !== modelKey(chosen));
  return [
    { label: 'Same as the open chat', hint: chosen ? undefined : '✓', run: () => choose() },
    ...(chosen ? [{ label: chosen.label, hint: '✓', run: () => choose(chosen) }] : []),
    ...others.map(m => ({ label: m.label, run: () => choose(m) })),
  ];
}

function removeFolders(root: string, list: ChatFolder[]) {
  const undo = removeChatFolders(root, list.map(folder => folder.id));
  if (undo) showToast(list.length === 1 ? `Removed folder “${list[0].name}”` : `Removed ${list.length} folders`,
    { action: { label: 'Undo', run: undo } });
}

/** Selection, keyboard navigation and menus all use the same visible row order. */
export function useSidebarSelection(
  snap: () => SidebarView, page: ComputedRef<ReturnType<typeof visibleHistory>>,
  query: ComputedRef<string>, live: ComputedRef<boolean>, mac: boolean,
) {
  const project = computed(() => snap().workspace);
  const groups = computed(() => page.value.visible);
  const sessions = computed(() => groups.value.flatMap(group => group.sessions));

  function newSession() {
    ui.settingsOpen = false;
    engine.newSession();
    focusComposer();
  }

  function createFolderItem(root: string) {
    return nameChatFolderItem(root, undefined, [], () => {
      if (project.value.root !== root) return;
      // A search hides empty folders and an activity filter hides them all; reveal the new one.
      ui.sessionFilter = '';
      historyFilter.value = '';
    });
  }

  const menuAnchor = (event: MouseEvent) => event.type === 'click' ? event.currentTarget as HTMLElement : null;
  function newChatFolder(event: MouseEvent) {
    openMenu(event, [createFolderItem(project.value.root)], menuAnchor(event), 'Chat folders');
  }

  /** Only selects: the person sees the rows and decides whether to delete them. */
  function selectDuplicates() {
    const list = likelyDuplicates(snap());
    if (!list.length) return showToast('No likely duplicates. Dial already clears empty chats.');
    ui.sessionFilter = '';
    historyFilter.value = '';
    const wanted = new Set(list.map(s => s.id));
    void nextTick(async () => { // Clearing a filter resets the page size, so grow it afterwards.
      historyLimit.value = Math.max(historyLimit.value, snap().sessions.length);
      await nextTick();
      ui.picked.clear();
      for (const s of sessions.value) if (wanted.has(s.id)) ui.picked.add(s.id);
      showToast(`Selected ${ui.picked.size} short ${ui.picked.size === 1 ? 'chat' : 'chats'} with the same name as a newer one. Review before deleting.`);
    });
  }

  function sidebarActions(event: MouseEvent) {
    if (event.defaultPrevented || (event.target as Element | null)?.closest('input, textarea, [contenteditable]')) return;
    openMenu(event, [
      { label: 'New chat', icon: 'plus', disabled: !live.value, run: newSession },
      createFolderItem(project.value.root),
      { divider: true },
      { label: 'Select likely duplicates…', icon: 'check', disabled: !live.value, run: selectDuplicates },
    ], null, 'Chats');
  }

  function folderActions(event: MouseEvent, folder: ChatFolder) {
    const root = project.value.root;
    if (ui.picked.has(folderKey(folder)) && ui.picked.size > 1) {
      openMenu(event, [selectionDeleteItem(root)], menuAnchor(event));
      return;
    }
    const choose = (id?: string) => changeChatFolders(() => setChatFolderIdentity(root, folder.id, id));
    const defaultId = identities.list.find(item => item.id === folder.defaultIdentityId)?.id;
    openMenu(event, [
      { label: 'New chat in folder', icon: 'plus', disabled: !live.value, run: () => {
        ui.settingsOpen = false;
        void newChatInFolder(root, folder.id).then(id => { if (id && folder.defaultModel) return startWithModel(id, folder.defaultModel); });
      } },
      { label: 'Default Identity', icon: 'identity', submenu: [
        { label: 'Default Dial', hint: defaultId ? undefined : '✓', run: () => choose() },
        ...identities.list.map(item => ({ label: item.name, hint: item.id === defaultId ? '✓' : undefined, run: () => choose(item.id) })),
      ] },
      { label: 'Default model', icon: 'chip', submenu: folderModelItems(root, folder) },
      nameChatFolderItem(root, folder),
      createFolderItem(root),
      { label: 'Remove folder (keep chats)', icon: 'trash', danger: true,
        run: () => removeFolders(root, [folder]),
      },
    ], menuAnchor(event), folder.name);
  }

  // Folders and chats share display order and the range anchor, not their underlying IDs.
  const folderKey = (folder: ChatFolder) => `folder:${folder.id}`;
  const rowKeys = computed(() => groups.value.flatMap(g => [
    ...(g.folder ? [folderKey(g.folder)] : []), ...g.sessions.map(s => s.id),
  ]));
  const anchor = ref<string | null>(null);

  /** A search or filter opens every folder to show its matches, without changing the saved state. */
  const foldersForcedOpen = computed(() => !!query.value || !!historyFilter.value);

  function pickRow(id: string, kind: ReturnType<typeof clickKind>) {
    const current = snap().sessions.find(s => s.selected)?.id ?? null;
    const next = pickAfter({ picked: ui.picked, anchor: anchor.value }, rowKeys.value, id, kind, current);
    ui.picked.clear();
    for (const pickedId of next.picked) ui.picked.add(pickedId);
    anchor.value = next.anchor;
  }

  function pickFolder(folder: ChatFolder, kind: ReturnType<typeof clickKind>) {
    pickRow(folderKey(folder), kind);
    if (kind === 'open' && !foldersForcedOpen.value) changeChatFolders(() => toggleChatFolder(project.value.root, folder.id, !folder.collapsed));
  }

  function pick(session: Session, kind: ReturnType<typeof clickKind>) {
    pickRow(session.id, kind);
    if (kind === 'open') {
      dismissSidebarDrawer();
      goToSession(session);
    }
  }

  const pickedSessions = computed(() => sessions.value.filter(s => ui.picked.has(s.id)));
  const pickedFolders = computed(() => groups.value.flatMap(g => g.folder && ui.picked.has(folderKey(g.folder)) ? [g.folder] : []));

  // macOS reports a primary Ctrl-click as contextmenu; some webviews also emit click.
  const macControlClick = (event: MouseEvent) => mac && event.button === 0 && event.ctrlKey;
  function pickOnClick(event: MouseEvent, run: (kind: ReturnType<typeof clickKind>) => void) {
    if (!macControlClick(event)) run(clickKind(event));
  }
  function rowContextMenu(event: MouseEvent, toggle: () => void, menu: () => void) {
    if (!macControlClick(event) || (event.target as Element).closest('.row-btn, input')) return menu();
    event.preventDefault();
    event.stopPropagation();
    toggle();
  }

  async function remove(root: string, list: Session[], selectedFolders: ChatFolder[]) {
    if (project.value.root !== root) return;
    if (!list.length) removeFolders(root, selectedFolders);
    else if (!await engine.deleteSessions(list, undefined,
      () => selectedFolders.length ? removeChatFolders(root, selectedFolders.map(folder => folder.id)) : undefined)) return;
    // Folders that could not be removed are still listed, and stay picked.
    const kept = new Set(chatFolders(root).map(folder => folder.id));
    if (project.value.root !== root) return;
    for (const s of list) ui.picked.delete(s.id);
    for (const folder of selectedFolders) if (!kept.has(folder.id)) ui.picked.delete(folderKey(folder));
  }

  function removePicked() {
    void remove(project.value.root, pickedSessions.value, pickedFolders.value);
  }

  function selectionDeleteItem(root: string) {
    const list = pickedSessions.value, selectedFolders = pickedFolders.value;
    const label = selectedFolders.length
      ? (list.length ? 'Delete selected (keep unselected chats)' : 'Remove selected folders (keep chats)')
      : `Move ${list.length} chats to Recently Deleted`;
    return { label, icon: 'trash', danger: true, hint: shortcutLabel('⌫', mac), run: () => remove(root, list, selectedFolders) };
  }

  function menuFor(event: MouseEvent, s: Session, anchor?: HTMLElement | null) {
    if (ui.picked.size > 1 && ui.picked.has(s.id)) {
      const root = project.value.root;
      const list = pickedSessions.value;
      const pinned = list.every(p => p.pinned);
      openMenu(event, pickedFolders.value.length ? [selectionDeleteItem(root)] : [
        {
          label: `${pinned ? 'Unpin' : 'Pin'} ${list.length} sessions`,
          icon: pinned ? 'unpin' : 'pin',
          run: () => list.forEach(p => engine.pinSession(p.id, !pinned)),
        },
        fileChatsItem(root, list),
        { divider: true },
        selectionDeleteItem(root),
      ], anchor);
      return;
    }
    // The session menu reads the whole conversation (export, compact…), which the sidebar is not handed.
    openMenu(event, sessionItems(snapshot.value as OpenSnapshot, s, "sidebar"), anchor);
  }

  // Bulk actions apply only to rows still visible in the current list, never hidden matches.
  watch(rowKeys, keys => {
    if (!ui.picked.size && !anchor.value) return;
    const visible = new Set(keys);
    for (const id of ui.picked) if (!visible.has(id)) ui.picked.delete(id);
    if (anchor.value && !visible.has(anchor.value)) anchor.value = null;
  }, { immediate: true });

  function onKey(event: KeyboardEvent) {
    const target = event.target as HTMLElement | null;
    const typing = target?.closest("input, textarea, select, [contenteditable]");
    if (typing || event.defaultPrevented || event.isComposing) return;
    if (ui.picked.size && (event.key === "Delete" || event.key === "Backspace") && !event.metaKey && !event.ctrlKey && !event.altKey) {
      event.preventDefault();
      removePicked();
    } else if (commandKey(event, mac) && !event.shiftKey && !event.altKey && event.key.toLowerCase() === "a") {
      event.preventDefault();
      for (const s of sessions.value) ui.picked.add(s.id);
    }
  }

  return {
    groups, sessions, pickedFolders, pickedSessions, folderKey, foldersForcedOpen,
    pick, pickFolder, pickOnClick, rowContextMenu, onKey, removePicked,
    newSession, newChatFolder, sidebarActions, folderActions, menuFor,
  };
}
