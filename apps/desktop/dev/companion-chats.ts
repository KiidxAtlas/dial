import type { CompanionChatChange, CompanionChats } from '../src/types';

/** The browser fixtures have no native chat catalog. Mirror the selection guard in both surfaces. */
export function changePreviewCompanionChats(before: CompanionChats, change: CompanionChatChange): CompanionChats {
  if (before.selected !== change.expected) throw new Error('The Companion chat changed');
  if (change.action === 'create') {
    const selected = `preview-companion-${crypto.randomUUID()}`;
    const titles = new Set(before.chats.map(chat => chat.title));
    let number = 2;
    while (titles.has(`Companion chat ${number}`)) number += 1;
    return { selected, chats: [...before.chats, { id: selected, title: `Companion chat ${number}` }] };
  }
  if (!before.chats.some(chat => chat.id === change.chatId)) throw new Error('Companion chat not found');
  if (change.action === 'select') return { ...before, selected: change.chatId };
  if (change.action === 'delete') {
    if (!before.chats.some(chat => chat.id === change.chatId && chat.title === change.title)) throw new Error('The Companion chat changed');
    const index = before.chats.findIndex(chat => chat.id === change.chatId);
    const chats = before.chats.filter(chat => chat.id !== change.chatId);
    if (!chats.length) chats.push({ id: `preview-companion-${crypto.randomUUID()}`, title: 'Companion chat' });
    return { chats, selected: before.selected === change.chatId ? chats[Math.min(index, chats.length - 1)]!.id : before.selected };
  }
  return { ...before, chats: before.chats.map(chat => chat.id === change.chatId ? { ...chat, title: change.title } : chat) };
}
