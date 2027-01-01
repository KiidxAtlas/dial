// Files, folders and addresses an answer names in plain text or inline code. This only reads the
// spelling; opening a file still resolves it against the project (see `openFileReference`).
import { FILE_NAME, isFileMention } from './promptMentions.ts';

export interface FileReference {
  /** As written, without its line suffix or a leading `./`. */
  path: string;
  start?: number;
  end?: number;
}

/** `src/a.ts`, `a.ts:12`, `a.ts:12:5`, `a.ts:12-20`, `a.ts#L4-L9` or an absolute path; else `null`. */
export function fileReference(text: string): FileReference | null {
  if (text.length > 4096 || /[\s*?|<>"'`${}=]/.test(text)) return null;
  const suffix = /(?::([1-9]\d*)(?:-([1-9]\d*)|:\d+)?|#L([1-9]\d*)(?:-L?([1-9]\d*))?)$/.exec(text);
  const path = (suffix ? text.slice(0, suffix.index) : text).replace(/^(?:\.[\\/])+/, '');
  // Judge an absolute path by the part after its root; `/data.json` alone is more often a route.
  const absolute = /^(?:[a-z]:[\\/]|\/)(?=[^\\/]+[\\/])/i.exec(path);
  if (!isFileMention(path.slice(absolute?.[0].length ?? 0).replaceAll('\\', '/'))) return null;
  if (!suffix) return { path };
  const start = Number(suffix[1] ?? suffix[3]), end = Number(suffix[2] ?? suffix[4] ?? start);
  return { path, start, end: Math.max(start, end) };
}

/** A project file link that `projectFileLink` in paths.ts reads back. */
export function fileHref({ path, start, end }: FileReference): string {
  const lines = start ? `#L${start}${end && end !== start ? `-L${end}` : ''}` : '';
  return encodeURI(path).replaceAll('#', '%23') + lines;
}

/** The address inline code holds and nothing else: `https://example.org`, `localhost:5173/a`. */
export function codeAddress(code: string): string | null {
  if (/[\s<>{}"'`*$\\]/.test(code)) return null;
  if (/^https?:\/\/[^/]/i.test(code)) return code;
  return /^(?:localhost|127\.0\.0\.1):\d{2,5}(?:[/?#]|$)/i.test(code) ? `http://${code}` : null;
}

/** Files named in prose. Stricter than inline code: a known file type, and never a product name
 * such as Node.js. */
export function findFileReferences(text: string): { start: number; end: number; reference: FileReference }[] {
  const found = [];
  for (const match of text.matchAll(/(^|[\s(["'])([^\s"'`()[\]{}<>,;]+)/g)) {
    const word = match[2].replace(/[.:!?]+$/, '');
    const reference = fileReference(word);
    if (!reference || !FILE_NAME.test(reference.path)) continue;
    if (/^[^\\/]+\.js$/i.test(reference.path) && !reference.start) continue;
    const start = match.index + match[1].length;
    found.push({ start, end: start + word.length, reference });
  }
  return found;
}
