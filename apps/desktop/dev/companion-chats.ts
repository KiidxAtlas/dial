import type { CompanionChatChange, CompanionChats } from '../src/types';

/** The browser fixtures have no native chat catalog. Mirror the selection guard in both surfaces. */
export function changePreviewCompanionChats(before: CompanionChats, change: CompanionChatChange): CompanionChats {
  if (before.selected !== change.expected) throw new Error('The Companion chat changed');
  if (change.action === 'create') {
    const selected = `preview-companion-${crypto.randomUUID()}`;
    return { selected, chats: [...before.chats, { id: selected, title: `Companion chat ${before.chats.length + 1}` }] };
  }
  if (!before.chats.some(chat => chat.id === change.chatId)) throw new Error('Companion chat not found');
  if (change.action === 'select') return { ...before, selected: change.chatId };
  return { ...before, chats: before.chats.map(chat => chat.id === change.chatId ? { ...chat, title: change.title } : chat) };
}
