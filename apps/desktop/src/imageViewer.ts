// The image viewer: generated images and image paths in answers open here, larger, with ways to
// open the file in the system viewer, show it in Finder or copy its path.

import { shallowRef } from "vue";
import { snapshot } from "./bridge";
import { relativeTo } from "./paths";
export { IMAGE_FILE as IMAGE_EXT } from './attachmentFormats';

export interface ViewedImage {
  /** The path as the conversation named it (relative to the project, or absolute). */
  path: string;
  /** The same file as an absolute path, for Finder and copying. */
  absolute: string;
  /** The project the path belongs to; `null` for a saved Type asset or external image. */
  root: string | null;
  /** Whether this image lives in a Type's assets folder rather than the project workspace. */
  asset?: boolean;
  /** Whether this image lies outside the open project workspace. */
  external?: boolean;
}

type AttachmentPreview = { name: string; url: string };
export const viewedImage = shallowRef<ViewedImage | { attachment: AttachmentPreview } | null>(null);

export function viewAttachment({ name, url }: AttachmentPreview) {
  viewedImage.value = { attachment: { name, url } };
}

/** Whether `path` is already an absolute POSIX or Windows path. */
export function isAbsolutePath(path: string): boolean {
  return path.startsWith("/") || /^[a-z]:[\\/]/i.test(path) || path.startsWith("\\\\");
}

/** `path` against the project `root`: `./a.png` and `a.png` → `root/a.png`; absolute stays. */
export function absoluteIn(root: string, path: string): string {
  if (isAbsolutePath(path)) return path;
  return `${root.replace(/[\\/]+$/, "")}/${path.replace(/^(\.\/)+/, "")}`;
}

export function viewImage(path: string) {
  const root = snapshot.value?.workspace?.root ?? null;
  const absolute = root ? absoluteIn(root, path) : isAbsolutePath(path) ? path : null;
  if (!absolute) return;
  const shown = root ? relativeTo(root, absolute) : path;
  const insideProject = root !== null && !isAbsolutePath(shown);
  viewedImage.value = {
    path: insideProject ? shown : path,
    absolute,
    root: insideProject ? root : null,
    external: !insideProject,
  };
}
