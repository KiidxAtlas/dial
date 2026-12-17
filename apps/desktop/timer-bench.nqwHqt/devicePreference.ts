// Versioned local device preferences. Each domain has its own key so writing the layout
// cannot overwrite appearance or terminal choices. These are not engine settings.
type PreferenceStorage = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>;

export function devicePreference<T>(legacyKey: string, parse: (raw: string | null) => T) {
  const key = `${legacyKey}.v1`;
  const storage = (): PreferenceStorage => localStorage;
  const save = (store: PreferenceStorage, value: T) => {
    store.setItem(key, JSON.stringify(value));
    // Never erase the only copy if writing the replacement fails.
    store.removeItem(legacyKey);
  };
  return {
    key,
    read(): T {
      try {
        const store = storage();
        const current = store.getItem(key);
        if (current !== null) return parse(current);
        const old = store.getItem(legacyKey);
        const value = parse(old);
        if (old !== null) {
          try { save(store, value); } catch { /* Keep using the legacy value this run. */ }
        }
        return value;
      } catch {
        return parse(null);
      }
    },
    write(value: T) {
      try { save(storage(), value); } catch { /* In-memory choices still work. */ }
    },
  };
}
