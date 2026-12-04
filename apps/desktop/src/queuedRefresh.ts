// Serialize refreshes and keep only the latest request that arrived during a read.
export function queuedRefresh() {
  let pending: (() => Promise<void>) | undefined;
  let draining: Promise<void> | undefined;

  async function drain() {
    try {
      while (pending) {
        const refresh = pending;
        pending = undefined;
        await refresh();
      }
    } finally {
      draining = undefined;
    }
  }

  return (refresh: () => Promise<void>) => {
    pending = refresh;
    return draining ??= Promise.resolve().then(drain);
  };
}
