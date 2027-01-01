// Joining and stripping project paths on any platform. The backend gives project-relative paths
// `/`-separated; the project root is native (`C:\Users\me\app` on Windows).

/** The separator `root` uses: `\` for a Windows path, `/` otherwise. */
export function separatorOf(root: string): "/" | "\\" {
  return /^[A-Za-z]:[\\/]|^\\\\/.test(root) || (root.includes("\\") && !root.includes("/")) ? "\\" : "/";
}

/** `relative` (`/`-separated) inside `root`, as a native absolute path. */
export function joinPath(root: string, relative: string): string {
  const sep = separatorOf(root);
  const rest = sep === "\\" ? relative.replace(/^[\\/]+/, "").replace(/\//g, sep) : relative.replace(/^\/+/, "");
  if (!rest) return root;
  return root.endsWith("/") || (sep === "\\" && root.endsWith(sep)) ? root + rest : root + sep + rest;
}

/** `path` relative to `root`, `/`-separated; `path` unchanged (but `/`-separated) when outside it.
 * Windows roots compare case-insensitively and accept either separator. */
export function relativeTo(root: string, path: string): string {
  const windows = separatorOf(root) === "\\";
  const norm = (p: string) => (windows ? p.replace(/\\/g, "/") : p).replace(/\/+$/, "");
  const base = norm(root), full = windows ? path.replace(/\\/g, "/") : path;
  const same = (a: string, b: string) => (windows ? a.toLowerCase() === b.toLowerCase() : a === b);
  if (root === "/" && full.startsWith("/")) return full.slice(1);
  if (base && same(full.slice(0, base.length), base) && full[base.length] === "/") return full.slice(base.length + 1);
  return full;
}

/** Conservative filter for restoring selections and linking command output.
 * This only checks display paths; the backend must still enforce containment. */
export function isProjectRelativePath(path: string): boolean {
  return path.length <= 4096 && !/[\\:\x00-\x1f\x7f]/.test(path) &&
    path.split('/').every(part => part !== '' && part !== '.' && part !== '..');
}

/** Decode a local `file:` URL (`file:///…` or `file://localhost/…`) to a native path; `null` for
 * remote hosts or malformed URLs. Does not check workspace containment. */
export function localFileUrlPath(href: string): string | null {
  const match = /^file:\/\/(?:localhost)?(\/[^?#]*)/i.exec(href);
  if (!match) return null;
  const decoded = decodeURIComponent(match[1]);
  // `file:///C:/work/a.ts` uses a leading slash before the Windows drive letter.
  return /^\/[a-z]:[\\/]/i.test(decoded) ? decoded.slice(1) : decoded;
}

function parseLineRange(href: string): { start: number; end: number } | null {
  const match = /#L([1-9]\d*)(?:-L([1-9]\d*))?$/.exec(href);
  const start = Number(match?.[1]), end = Number(match?.[2] ?? start);
  return Number.isSafeInteger(start) && Number.isSafeInteger(end) && end >= start ? { start, end } : null;
}

/** Decode a local `file:` URL regardless of workspace containment, preserving any `#L` line range.
 * Returns `null` for remote hosts or non-`file:` URLs. A malformed percent escape throws URIError. */
export function externalFileLink(href: string) {
  if (!/^file:/i.test(href)) return null;
  const path = localFileUrlPath(href);
  if (!path) return null;
  return { path, lines: parseLineRange(href) };
}

/** Decode a file citation, not a URL or a fragment. Local `file:` URLs are accepted only when they
 * fall inside `root`. This formats its display path; the backend still resolves it inside the
 * project. A malformed percent escape throws URIError. */
export function projectFileLink(root: string, href: string) {
  if (!href || href.startsWith("#")) return null;
  let path: string;
  if (/^file:/i.test(href)) {
    const local = localFileUrlPath(href);
    if (!local) return null;
    const rel = relativeTo(root, local);
    if (rel === local) return null;
    path = rel.replace(/^\.\//, "");
  } else {
    const decoded = decodeURIComponent(href.replace(/[?#].*$/, ""));
    // Markdown percent-encodes Windows backslashes. A single drive separator is not a URL scheme.
    if (/^[a-z][a-z\d+.-]*:/i.test(href) &&
        !(separatorOf(root) === "\\" && /^[a-z]:[\\/](?![\\/])/i.test(decoded))) return null;
    path = relativeTo(root, decoded).replace(/^\.\//, "");
  }
  if (!path) return null;
  return { path, lines: parseLineRange(href) };
}

/** `path` as one shell word: unquoted when plain, otherwise in the host shell's quotes. */
export function shellQuote(path: string, windows = navigator.platform.startsWith('Win')): string {
  const word = path.startsWith('-') ? `./${path}` : path;
  if (/^[\w./@+:-]+$/.test(word)) return word;
  // Windows file names cannot contain a double quote.
  return windows ? `"${word}"` : `'${word.replaceAll("'", "'\\''")}'`;
}
