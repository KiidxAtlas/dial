import { reactive, watch } from "vue";
import { devicePreference } from "./devicePreference";

function parsePreference(raw: string | null) {
  try {
    const saved = JSON.parse(raw ?? "null");
    return {
      companion: saved?.companion !== false,
      types: saved?.types !== false,
      identities: saved?.identities !== false,
      routines: saved?.routines !== false,
    };
  } catch {
    return { companion: true, types: true, identities: true, routines: true };
  }
}
export const SIDEBAR_DEFAULTS = parsePreference(null);
const preference = devicePreference("dial.sidebar-sections", parsePreference);

export const sidebarSections = reactive(preference.read());
export type SidebarSection = keyof typeof sidebarSections;
watch(sidebarSections, (shown) => preference.write(shown), { flush: "sync" });
