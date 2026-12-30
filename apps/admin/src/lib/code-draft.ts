import type { Draft } from "./theme-code.ts";

const STORE = "drafts";

const open = () =>
  new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open("admin-theme-code", 1);
    request.onupgradeneeded = () => request.result.createObjectStore(STORE);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });

async function inStore(
  mode: IDBTransactionMode,
  work: (store: IDBObjectStore) => IDBRequest,
): Promise<Draft | undefined> {
  const db = await open();
  try {
    return await new Promise((resolve, reject) => {
      const transaction = db.transaction(STORE, mode);
      const request = work(transaction.objectStore(STORE));
      transaction.oncomplete = () => resolve(request.result);
      transaction.onabort = () => reject(transaction.error);
    });
  } finally {
    db.close();
  }
}

export const storedDraft = (key: string): Promise<Draft | undefined> =>
  inStore("readonly", (store) => store.get(key));

/** Keeps the newest draft in this browser; `failed` when the browser does not let it. */
export function draftKeeper(key: string, failed: () => void) {
  let next: { draft: Draft | undefined } | undefined;
  let writing = false;
  return async (draft: Draft | undefined) => {
    next = { draft };
    if (writing) return;
    writing = true;
    try {
      while (next) {
        const { draft: now } = next;
        next = undefined;
        await inStore("readwrite", (store) => (now ? store.put(now, key) : store.delete(key)));
      }
    } catch {
      failed();
    } finally {
      writing = false;
    }
  };
}
