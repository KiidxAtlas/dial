import { reactive, watch } from "vue";
import { BAUDS, ENDINGS, serialSettings, type Ending } from "./boardConsole";
import { devicePreference } from "./devicePreference";

const defaults = serialSettings(null);
function parseBoards(raw: string | null) {
  const saved = JSON.parse(raw ?? "null");
  return {
    showShortcut: saved?.showShortcut !== false,
    allPorts: saved?.allPorts === true,
    baud: BAUDS.includes(saved?.baud) ? Number(saved.baud) : defaults.baud,
    ending: typeof saved?.ending === "string" && Object.hasOwn(ENDINGS, saved.ending) ? saved.ending as Ending : defaults.ending,
  };
}
export const BOARDS_DEFAULTS = parseBoards(null);
const boards = devicePreference("dial.boards.preferences", parseBoards);
function parseVm(raw: string | null) {
  const saved = JSON.parse(raw ?? "null");
  return {
    showShortcut: saved?.showShortcut !== false,
    expandReadiness: saved?.expandReadiness === true,
    firstProvider: saved?.firstProvider === "vmware" ? "vmware" : "virtualbox",
  };
}
export const VM_DEFAULTS = parseVm(null);
const vm = devicePreference("dial.vm.preferences", parseVm);

export const boardPrefs = reactive(boards.read());
export const vmPrefs = reactive(vm.read());
watch(boardPrefs, value => boards.write(value), { flush: "sync" });
watch(vmPrefs, value => vm.write(value), { flush: "sync" });
