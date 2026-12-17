import { computed } from "vue";
import { commandResult } from "./commandRunner";
import { confirmation } from "./confirmation";
import { viewedImage } from "./imageViewer";
import { ui } from "./ui";

/** Native webviews draw above DOM dialogs, sheets and menus, regardless of z-index. */
export const browserCovered = computed(() =>
  ui.settingsOpen || !!ui.identityEditorId || ui.paletteOpen || ui.shortcutsOpen || ui.modelPickerOpen ||
  !!ui.menu || !!viewedImage.value || !!confirmation.value || !!commandResult.value,
);
