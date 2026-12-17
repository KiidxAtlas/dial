/**
 * A readable name for a model ID or label. Local models are addressed by absolute path; show
 * `org/name` from a Hugging Face cache path (with the quant for a GGUF file), otherwise the file
 * or folder name. Anything that is not an absolute path is returned unchanged. Display only:
 * selection and routing keep the full ID. Mirrors `display_model_name` in `src-tauri/src/model.rs`.
 */
export function displayModelName(id: string): string {
  const trimmed = id.trim().replace(/[\\/]+$/, "");
  const absolute = trimmed.startsWith("/") || trimmed.startsWith("~/") || trimmed.startsWith("\\\\")
    || /^[A-Za-z]:[\\/]/.test(trimmed);
  if (!absolute) return id;
  const parts = trimmed.split(/[\\/]/).filter(Boolean);
  const file = parts[parts.length - 1] ?? trimmed;
  const stem = /\.gguf$/i.test(file) ? file.slice(0, -5) : null;
  const repoPart = parts.find((part) => part.startsWith("models--"));
  if (repoPart) {
    const repo = repoPart.slice("models--".length).replaceAll("--", "/");
    return stem ? `${repo} · ${stem}` : repo;
  }
  return stem ?? file;
}

/** The name to show for a model row: its label, else its ID, never a raw local path. */
export function modelRowName(row: { label?: string | null; model_id?: string; modelId?: string }): string {
  return displayModelName(row.label || row.model_id || row.modelId || "");
}
