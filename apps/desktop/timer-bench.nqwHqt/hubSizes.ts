// Download sizes and RAM fit for Hugging Face repos in the Model Library.
import { formatModelBytes as size } from './modelDownloadProgress';

export interface SizedFile { path: string; size: number; split: boolean }
type Fit = { label: string; tone: 'fits' | 'tight' | 'wont'; estimatedMemory: string; tip: string };

/** Rough RAM-fit classification from on-disk weight size (weights + ~25% KV/overhead + 1.5 GiB). */
export function weightFit(bytes: number, ram: number | null | undefined): Fit | null {
  if (!ram || !bytes) return null;
  const est = bytes * 1.25 + 1.5 * 1024 ** 3;
  // Both figures in GiB, the unit RAM is counted in; download sizes elsewhere stay in the Hub's decimal GB.
  const estimatedMemory = `~${(est / 1024 ** 3).toFixed(1)} GiB`;
  const tip = `Rough estimate ${estimatedMemory} resident against ${Math.round(ram / 1024 ** 3)} GiB system RAM (actual KV usage depends on context length)`;
  const tone = est <= ram * 0.6 ? 'fits' : est <= ram * 0.75 ? 'tight' : 'wont';
  const label = tone === 'fits' ? 'Fits RAM' : tone === 'tight' ? 'Tight in RAM' : 'Large for RAM';
  return { label, tone, estimatedMemory, tip };
}

/** The quantization in a GGUF file name (Q4_K_M, IQ2_XXS, BF16…), or the file name itself. */
export function quant(path: string) {
  const name = path.slice(path.lastIndexOf('/') + 1);
  return name.match(/(?:^|[-_.])((?:I?Q|TQ)\d+(?:_[A-Z0-9]+)*|BF16|F16|F32|MXFP4(?:_MOE)?)(?=[-_.])/i)?.[1] ?? name;
}

/** A GGUF weight file, not a vision projector (mmproj) that pairs with one. */
export const isGgufWeight = (path: string) => path.toLowerCase().endsWith('.gguf') && !/mmproj/i.test(path);

/** Listings can name a folder as its own entry; it has no size and is not a file to download. */
function withoutFolders(files: SizedFile[]) {
  const folders = new Set<string>();
  for (const { path } of files) for (let at = path.lastIndexOf('/'); at > 0; at = path.lastIndexOf('/', at - 1)) folders.add(path.slice(0, at));
  return files.filter(f => !folders.has(f.path));
}

/** Files whose missing size would make a total meaningless; an empty marker or `__init__.py` is not one. */
const WEIGHTS = /\.(safetensors|gguf|bin|pt|pth|ckpt|onnx|npz|h5|msgpack|mlmodel|tflite)$/i;

/** A whole repository's size; zero (unknown) when nothing has a size or the Hub left a weight file's size out. */
export function repoTotal(files: SizedFile[]) {
  const listed = withoutFolders(files);
  return listed.some(f => !f.size && WEIGHTS.test(f.path)) ? 0 : listed.reduce((sum, f) => sum + f.size, 0);
}

type Download = { bytes: number; label: string; file?: string };

/** The summary, one-click download and expanded choices for a Hub result. */
export function hubDownloadOptions(files: SizedFile[], gguf: boolean, ram: number | null | undefined) {
  const quants = gguf
    ? files.filter(f => isGgufWeight(f.path)).sort((a, b) => a.size - b.size).map(f => ({
        ...f,
        label: quant(f.path),
        downloadSize: f.size ? size(f.size) : 'Size unknown',
        fit: f.split ? null : weightFit(f.size, ram),
        choice: null as 'largest' | 'smaller' | null,
      }))
    : [];
  if (!gguf) {
    const bytes = repoTotal(files);
    const summary = bytes ? size(bytes) : 'Size unknown';
    const pick: Download | null = bytes ? { bytes, label: summary } : null;
    return { pick, summary, fit: weightFit(bytes, ram), quants, quantCount: 0 };
  }

  const usable = quants.filter(f => !f.split && f.size > 0);
  const quantCount = usable.length;
  const largest = usable.filter(f => f.fit?.tone === 'fits').pop();
  const primary = largest ?? usable[0];
  const pick: Download | null = primary ? { bytes: primary.size, file: primary.path, label: `${primary.label} · ${primary.downloadSize}` } : null;
  if (largest && quants.length > 1) {
    largest.choice = 'largest';
    const smaller = usable.filter(f => f.size < largest.size).pop();
    if (smaller) smaller.choice = 'smaller';
  }
  const summary = quantCount > 1 ? `${quantCount} files · ${usable[0].downloadSize}–${usable[quantCount - 1].downloadSize}`
    : primary ? primary.downloadSize
    : quants.some(f => !f.split) ? 'Size unknown'
    : quants.length ? 'Split GGUF only · not supported' : 'No GGUF files';
  return { pick, summary, fit: primary?.fit ?? null, quants, quantCount };
}
