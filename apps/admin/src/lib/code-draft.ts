import type { Draft } from "./theme-code.ts";

const STORE = "drafts";
let connection: Promise<IDBDatabase> | undefined;

const connect = () =>
  new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open("admin-theme-code", 1);
    request.onupgradeneeded = () => request.result.createObjectStore(STORE);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });

export async function openDraftStore(owner: string, failed: () => void) {
  connection ??= connect();
  const db = await connection;
  const writing = () => {
    const transaction = db.transaction(STORE, "readwrite", { durability: "relaxed" });
    transaction.onabort = failed;
    return { transaction, store: transaction.objectStore(STORE) };
  };
  return {
    load: () =>
      new Promise<Draft | undefined>((resolve, reject) => {
        const request = db.transaction(STORE).objectStore(STORE).get(owner);
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error);
      }),
    keep(draft: Draft | undefined) {
      const { transaction, store } = writing();
      if (draft) store.put(draft, owner);
      else store.delete(owner);
      // Without this the browser drops what was typed right before the page closed.
      transaction.commit();
    },
    forget(sent: Draft) {
      const { store } = writing();
      const request = store.get(owner);
      request.onsuccess = () => {
        if (JSON.stringify(request.result) === JSON.stringify(sent)) store.delete(owner);
      };
    },
  };
}
