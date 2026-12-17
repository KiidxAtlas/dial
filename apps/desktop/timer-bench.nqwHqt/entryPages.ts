// Snapshot readers keep immutable arrays (including older, throttled frames). Copy only
// touched pages during streaming. Don't chain proxies: old frames must be collectible.
const size = 128;
const pages = new WeakMap<readonly unknown[], unknown[][]>();
export function paged(entries: readonly unknown[]) { return pages.has(entries); }

export function sharesPrefix(a: readonly unknown[], b: readonly unknown[], length: number): boolean {
  if (length > a.length || length > b.length) return false;
  const left = pages.get(a), right = pages.get(b);
  for (let i = 0; i < length;) {
    if (left && right && i % size === 0 && left[i / size] === right[i / size]) i += size;
    else if (a[i] !== b[i]) return false;
    else i++;
  }
  return true;
}

export function patchEntries<T>(prev: T[], from = prev.length, tail: T[] = [], updates: [number, T][] = []): T[] {
  const keep = Math.min(from, prev.length);
  const length = keep + tail.length;
  let old = pages.get(prev) as T[][] | undefined;
  if (!old) {
    old = [];
    for (let i = 0; i < keep; i += size) old.push(prev.slice(i, i + size));
    if (keep === prev.length) pages.set(prev, old);
  }
  const blocks = old.slice(0, Math.ceil(keep / size));
  if (keep % size) blocks[blocks.length - 1] = blocks[blocks.length - 1].slice(0, keep % size);
  function set(i: number, value: T) {
    const p = Math.floor(i / size);
    if (!blocks[p]) blocks[p] = [];
    else if (blocks[p] === old![p]) blocks[p] = blocks[p].slice();
    blocks[p][i % size] = value;
  }
  tail.forEach((value, i) => set(keep + i, value));
  for (const [i, value] of updates) if (i >= 0 && i < length) set(i, value);
  return view(blocks, length);
}

function view<T>(blocks: T[][], length: number): T[] {

  // Array methods use HasProperty as well as Get. Route bulk reads to dense pages.
  const index = (key: PropertyKey) => typeof key === 'string' && Number.isInteger(+key) && +key >= 0 && +key < length && String(+key) === key;
  const at = (i: number) => blocks[Math.floor(i / size)][i % size];
  const result: T[] = new Proxy<T[]>([], {
    get(target, key, receiver) {
      if (key === 'length') return length;
      if (index(key)) return at(Number(key));
      if (key === Symbol.iterator) return function*() { for (const block of blocks) yield* block; };
      if (key === 'forEach') return (fn: (value: T, index: number, array: T[]) => void, context?: unknown) => {
        let i = 0;
        for (const block of blocks) for (const item of block) fn.call(context, item, i++, receiver);
      };
      if (key === 'slice') return (start?: number, end?: number) => {
        if (start !== undefined || end !== undefined) return Array.prototype.slice.call(receiver, start, end);
        const copy: T[] = [];
        for (const block of blocks) copy.push(...block);
        return copy;
      };
      return Reflect.get(target, key, receiver);
    },
    has: (target, key) => index(key) || Reflect.has(target, key),
    ownKeys: () => [...Array.from({ length }, (_, i) => String(i)), 'length'],
    getOwnPropertyDescriptor: (target, key) => index(key)
      ? { value: at(Number(key)), enumerable: true, configurable: true }
      : key === 'length' ? { value: length, writable: true } : Reflect.getOwnPropertyDescriptor(target, key),
    set: () => false,
    deleteProperty: () => false,
  });
  pages.set(result, blocks);
  return result;
}
