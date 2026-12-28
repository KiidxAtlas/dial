import type { Setting } from "../../types";

/** Single-layer preferences reuse SRow’s comparison and reset affordance but keep their
 * own setter. Reset one value without disturbing other device or chat choices. */
export function localComparison<T>(value: T, fallback: T, save: (value: T) => void, label?: string) {
  if (value === fallback) return {};
  const text = label ?? (typeof fallback === "boolean" ? (fallback ? "On" : "Off") : String(fallback));
  return { modified: true, comparison: `Default: ${text}`, onReset: () => save(fallback) };
}

// Some experiments live beside related stable controls, and not all use the key prefix.
export function isExperiment(setting: Setting) {
  return setting.tab === "Experimental" || setting.key.startsWith("experimental.");
}
