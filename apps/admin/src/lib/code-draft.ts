import type { Change, Draft } from "./theme-code.ts";

const STORE = "drafts";

type Rest = Omit<Draft, "changes" | "textBefore">;
type Stored = { change: Change; textBefore: string | null };

const connect = () =>
  new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open("admin-theme-code", 1);
    request.onupgradeneeded = () => request.result.createObjectStore(STORE);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });

const answer = <T>(request: IDBRequest<T>) =>
  new Promise<T>((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });

export async function openDraftStore(owner: string, failed: () => void) {
  const db = await connect();
  const files = IDBKeyRange.bound([owner, ""], [owner, []]);
  let kept: Draft | undefined;

  const load = async (): Promise<Draft | undefined> => {
    const store = db.transaction(STORE).objectStore(STORE);
    const [rest, paths, stored] = await Promise.all([
      answer<Rest | undefined>(store.get([owner])),
      answer(store.getAllKeys(files)),
      answer<Stored[]>(store.getAll(files)),
    ]);
    if (!rest) return undefined;
    const byPath = <T>(pick: (one: Stored) => T) =>
      Object.fromEntries(stored.map((one, i) => [(paths[i] as string[])[1] ?? "", pick(one)]));
    kept = {
      ...rest,
      changes: byPath((one) => one.change),
      textBefore: byPath((one) => one.textBefore),
    };
    return kept;
  };

  const keep = (draft: Draft | undefined) => {
    const transaction = db.transaction(STORE, "readwrite", { durability: "relaxed" });
    transaction.onabort = failed;
    const store = transaction.objectStore(STORE);
    if (draft) {
      const { changes, textBefore, ...rest } = draft;
      store.put(rest, [owner]);
      for (const path of Object.keys(kept?.changes ?? {}))
        if (!(path in changes)) store.delete([owner, path]);
      for (const [path, change] of Object.entries(changes)) {
        const before = textBefore[path] ?? null;
        if (kept && kept.changes[path] === change && kept.textBefore[path] === before) continue;
        store.put({ change, textBefore: before } satisfies Stored, [owner, path]);
      }
    } else {
      store.delete([owner]);
      store.delete(files);
    }
    // Without this the browser drops what was typed right before the page closed.
    transaction.commit();
    kept = draft;
  };

  return { load, keep, close: () => db.close() };
}
