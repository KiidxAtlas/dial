// Desktop-only organization. Folder membership does not change the engine workspace.
import { shallowReactive } from 'vue';

export interface FolderModel { provider: string; modelId: string; label: string }
export interface ChatFolder { id: string; name: string; sessions: string[]; collapsed: boolean; defaultIdentityId?: string; defaultModel?: FolderModel }
const prefix = 'dial.chat-folders:';
const projects = shallowReactive(new Map<string, ChatFolder[]>());

function folderModel(value: unknown): FolderModel | undefined {
  const { provider, modelId, label } = (value && typeof value === 'object' ? value : {}) as Partial<FolderModel>;
  return typeof provider === 'string' && typeof modelId === 'string' && typeof label === 'string' ? { provider, modelId, label } : undefined;
}

function decode(raw: string | null): ChatFolder[] {
  try {
    const data: unknown = JSON.parse(raw ?? '[]');
    return Array.isArray(data) ? data.filter((f): f is ChatFolder =>
      f && typeof f.id === 'string' && typeof f.name === 'string' &&
      typeof f.collapsed === 'boolean' && Array.isArray(f.sessions) &&
      f.sessions.every((id: unknown) => typeof id === 'string')).map(folder => ({
        ...folder, defaultIdentityId: typeof folder.defaultIdentityId === 'string' ? folder.defaultIdentityId : undefined,
        defaultModel: folderModel(folder.defaultModel),
      })) : [];
  } catch { return []; }
}

export function chatFolders(root: string): ChatFolder[] {
  const cached = projects.get(root);
  if (cached) return cached;
  try { return load(root); } catch { return []; }
}

function load(root: string) {
  return decode(localStorage.getItem(prefix + root));
}

// Start from disk so a change made in another window isn't overwritten by a stale menu.
function update(root: string, change: (folders: ChatFolder[]) => ChatFolder[]) {
  const next = change(load(root));
  localStorage.setItem(prefix + root, JSON.stringify(next));
  projects.set(root, next);
}

// Absent in Vite SSR test imports; the browser keeps windows in sync.
if (typeof window !== 'undefined') window.addEventListener('storage', ({ key, newValue }) => {
  if (key?.startsWith(prefix)) projects.set(key.slice(prefix.length), decode(newValue));
  else if (key === null) projects.clear();
});

export function nameChatFolder(root: string, name: string, id?: string, sessions: string[] = []) {
  name = name.trim();
  if (!name || name.length > 80) throw new Error('Enter a folder name between 1 and 80 characters.');
  update(root, list => {
    if (list.some(f => f.id !== id && f.name.toLowerCase() === name.toLowerCase())) {
      throw new Error('A folder with that name already exists.');
    }
    if (id) return list.map(f => f.id === id ? { ...f, name } : f);
    return [...withoutSessions(list, sessions), { id: crypto.randomUUID(), name, sessions, collapsed: false }];
  });
}

export function setChatFolderIdentity(root: string, folderId: string, defaultIdentityId?: string) {
  update(root, list => {
    if (!list.some(f => f.id === folderId)) throw new Error('That folder no longer exists.');
    return list.map(f => f.id === folderId ? { ...f, defaultIdentityId } : f);
  });
}

export function setChatFolderModel(root: string, folderId: string, model?: FolderModel) {
  const defaultModel = model && { provider: model.provider, modelId: model.modelId, label: model.label };
  update(root, list => {
    if (!list.some(f => f.id === folderId)) throw new Error('That folder no longer exists.');
    return list.map(f => f.id === folderId ? { ...f, defaultModel } : f);
  });
}

function withoutSessions(list: ChatFolder[], ids: string[]) {
  return list.map(f => ({ ...f, sessions: f.sessions.filter(id => !ids.includes(id)) }));
}

export function fileChats(root: string, ids: string[], folderId?: string) {
  update(root, list => {
    if (folderId && !list.some(f => f.id === folderId)) throw new Error('That folder no longer exists.');
    return withoutSessions(list, ids).map(f => f.id === folderId ? { ...f, sessions: [...f.sessions, ...ids], collapsed: false } : f);
  });
}

export function reorderChatFolder(root: string, id: string, targetId: string, side: 'before' | 'after') {
  if (id === targetId) return;
  update(root, list => {
    const from = list.findIndex(f => f.id === id);
    const to = list.findIndex(f => f.id === targetId);
    if (from < 0 || to < 0) return list;
    const [folder] = list.splice(from, 1);
    list.splice(to - Number(from < to) + Number(side === 'after'), 0, folder);
    return list;
  });
}

export function toggleChatFolder(root: string, id: string) {
  update(root, list => list.map(f => f.id === id ? { ...f, collapsed: !f.collapsed } : f));
}

export function deleteChatFolders(root: string, ids: string[]) {
  update(root, list => list.filter(f => !ids.includes(f.id)));
}
