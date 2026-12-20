// Drafts and follow-up queues are local to this app. Keep images in IndexedDB, not localStorage.
export const DRAFTS = "drafts";
export const DRAFT_ATTACHMENTS = 'draftAttachments';
export const QUEUES = "queues";
export const EDITOR_DRAFTS = "editorDrafts";
let database: Promise<IDBDatabase> | undefined;

function open() {
  return database ??= new Promise((resolve, reject) => {
    const request = indexedDB.open("dial-desktop-drafts", 4);
    request.onupgradeneeded = () => {
      for (const name of [DRAFTS, DRAFT_ATTACHMENTS, QUEUES, EDITOR_DRAFTS]) {
        if (!request.result.objectStoreNames.contains(name)) request.result.createObjectStore(name);
      }
    };
    request.onsuccess = () => {
      const db = request.result;
      db.onversionchange = () => { db.close(); database = undefined; };
      resolve(db);
    };
    request.onerror = () => { database = undefined; reject(request.error); };
  });
}

/** Read a consistent snapshot, including when a queue transfer changes several stores. */
export async function readLocal(store: string, key: string): Promise<unknown> {
  return (await readStores([store], key))[0];
}

export async function readStores(stores: string[], key: string): Promise<unknown[]> {
  const db = await open();
  const tx = db.transaction(stores);
  return Promise.all(stores.map(store => new Promise((resolve, reject) => {
    const request = tx.objectStore(store).get(key);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  })));
}

/** Discover saved drafts without loading their text or image attachments. */
export async function localKeys(store: string): Promise<IDBValidKey[]> {
  const db = await open();
  return new Promise((resolve, reject) => {
    const request = db.transaction(store).objectStore(store).getAllKeys();
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

/** Resolve after commit, not just after put(), so the UI never clears unsaved text. */
export function writeLocal(key: string, records: Record<string, unknown>): Promise<void> {
  return writeBatch(Object.keys(records), [[key, records]]);
}

/** Rename a draft subtree atomically: never delete the old keys if the new puts fail. */
export function writeEditorDrafts(records: Map<string, unknown>): Promise<void> {
  return writeBatch([EDITOR_DRAFTS], Array.from(records, ([key, value]) => [key, { [EDITOR_DRAFTS]: value }]));
}

async function writeBatch(stores: string[], rows: [string, Record<string, unknown>][]): Promise<void> {
  const db = await open();
  return new Promise((resolve, reject) => {
    const tx = db.transaction(stores, "readwrite");
    tx.oncomplete = () => resolve();
    tx.onabort = () => reject(tx.error ?? new Error("Local storage transaction aborted"));
    tx.onerror = () => reject(tx.error ?? new Error("Could not write local storage"));
    try {
      for (const [key, records] of rows) {
        for (const [name, value] of Object.entries(records)) {
          const store = tx.objectStore(name);
          if (value === undefined) store.delete(key);
          else store.put(value, key);
        }
      }
    } catch (error) {
      tx.abort();
      reject(error);
    }
  });
}
