import { isProjectRelativePath } from './paths.ts';

export interface PromptPart {
  text: string;
  /** The project file this part mentions; its text is the path without backticks. */
  path?: string;
  /** The web address this part is. */
  url?: string;
}

/** Names that are files even without a folder. `snap.changes` and `v1.2` are not. */
export const FILE_NAME = /\.(?:[cm]?[jt]sx?|vue|rs|py|rb|go|java|kt|swift|c|h|cc|cpp|hpp|cs|md|txt|json|ya?ml|toml|lock|html?|s?css|sql|sh|ps1|csv|xml|svg|png|jpe?g|gif|webp|pdf)$/i;

export function isFileMention(path: string): boolean {
  if (/\s/.test(path) || !isProjectRelativePath(path)) return false;
  return FILE_NAME.test(path) || (path.includes('/') && /[^/]\.[a-z]\w{0,9}$/i.test(path));
}

/** Split a sent prompt around its web addresses and the file mentions the composer writes (`path` in single backticks).
 * Fenced blocks, commands and other inline code stay as they were typed. */
export function promptParts(text: string): PromptPart[] {
  const parts: PromptPart[] = [];
  let from = 0, fence = '';
  // Whole fence lines first, so backticks inside a pasted block are never read as mentions.
  for (const match of text.matchAll(/^[ \t]*(`{3,}|~{3,}).*$|(?<!`)`([^`\n]+)`(?!`)|\bhttps?:\/\/[^\s<>"'`]+/gm)) {
    if (match[1]) {
      if (!fence) fence = match[1];
      else if (match[1][0] === fence[0] && match[1].length >= fence.length) fence = '';
      continue;
    }
    if (fence) continue;
    if (!match[2]) {
      let url = match[0].replace(/[.,;:!?\]}]+$/, '');
      if (!url.includes('(')) url = url.replace(/\)[.,;:!?)]*$/, '');
      if (match.index > from) parts.push({ text: text.slice(from, match.index) });
      parts.push({ text: url, url });
      from = match.index + url.length;
      continue;
    }
    if (!isFileMention(match[2])) continue;
    if (match.index > from) parts.push({ text: text.slice(from, match.index) });
    parts.push({ text: match[2], path: match[2] });
    from = match.index + match[0].length;
  }
  if (from < text.length || !parts.length) parts.push({ text: text.slice(from) });
  return parts;
}
