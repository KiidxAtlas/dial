import { devicePreference } from './devicePreference.ts';
import { clampSidebarWidth } from './layoutRoom.ts';

export const workspacePreference = devicePreference('dial.workspace', (raw): { narrowWidth: number; wideWidth: number; sidebarWidth: number | null; previewAutoOpenOptIn: boolean } => {
  const defaults = { narrowWidth: 300, wideWidth: 620, sidebarWidth: null, previewAutoOpenOptIn: false };
  try {
    const value = JSON.parse(raw ?? 'null');
    return {
      narrowWidth: Number.isFinite(value?.narrowWidth) ? value.narrowWidth : defaults.narrowWidth,
      wideWidth: Number.isFinite(value?.wideWidth) ? value.wideWidth : defaults.wideWidth,
      sidebarWidth: Number.isFinite(value?.sidebarWidth) ? clampSidebarWidth(value.sidebarWidth) : null,
      // Resizing also persisted the old autoOpenPreviews default; it did not record consent.
      previewAutoOpenOptIn: value?.previewAutoOpenOptIn === true,
    };
  } catch {
    return defaults;
  }
});
