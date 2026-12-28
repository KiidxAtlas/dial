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

const titled = (words: string) => words.split("-").filter(Boolean).map((word) => ` ${word[0].toUpperCase()}${word.slice(1)}`).join("");

/**
 * The name people use for a model whose provider sent only its ID: `claude-opus-5-6` reads
 * "Claude Opus 5.6". A dated release keeps its date, so two releases never look the same.
 * Unrecognised names are returned as `displayModelName` gives them. Never show this as an ID.
 */
export function friendlyModelName(label: string): string {
  const name = displayModelName(label);
  const claude = /^claude-(?:([a-z]+)-(\d+)(?:-(\d{1,2}))?|(\d+)(?:-(\d{1,2}))?-([a-z]+))(?:-(\d{8}))?$/.exec(name);
  if (claude) {
    const [, family, major, minor, oldMajor, oldMinor, oldFamily, date] = claude;
    const version = (a: string, b?: string) => b ? `${a}.${b}` : a;
    const words = family ? `${titled(family)} ${version(major, minor)}` : ` ${version(oldMajor, oldMinor)}${titled(oldFamily)}`;
    return `Claude${words}${date ? ` (${date})` : ""}`;
  }
  const other = /^(gpt|gemini)-(\d+(?:\.\d+)?[a-z]?)((?:-[a-z]+)*)$/.exec(name);
  return other ? `${other[1] === "gpt" ? "GPT-" : "Gemini "}${other[2]}${titled(other[3])}` : name;
}

const PROVIDER_NAMES = new Map(Object.entries({
  anthropic: "Anthropic", openai: "OpenAI", chatgpt: "ChatGPT", google: "Google", gemini: "Google Gemini",
  openrouter: "OpenRouter", ollama: "Ollama", lmstudio: "LM Studio", mlx: "MLX", gguf: "GGUF", apple: "Apple",
  xai: "xAI", groq: "Groq", deepseek: "DeepSeek", mistral: "Mistral",
}));

/** A provider's own spelling of its name. IDs a user made up are returned unchanged. Display only. */
export function providerName(id: string): string {
  return PROVIDER_NAMES.get(id) ?? id;
}
