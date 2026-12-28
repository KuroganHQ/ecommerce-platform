export type SaveState = { at: "saved" | "waiting" | "saving" } | { at: "refused"; error: unknown };

export function autosave<T>(options: {
  save: (content: T) => Promise<void>;
  stops: (error: unknown) => boolean;
  show: (state: SaveState) => void;
  wait?: number;
}) {
  const { save, stops, show, wait = 800 } = options;
  let unsaved: { content: T } | undefined;
  let changed = false;
  let stopped = false;
  let running: Promise<unknown> | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const soon = () => {
    clearTimeout(timer);
    if (changed && !stopped && !running) timer = setTimeout(() => void hold(once), wait);
  };
  async function hold<R>(work: () => Promise<R>): Promise<R> {
    clearTimeout(timer);
    const now = work();
    running = now;
    try {
      return await now;
    } finally {
      running = undefined;
      soon();
    }
  }
  const idle = async () => {
    while (running) await running.catch(() => {});
  };
  async function once(): Promise<void> {
    const sent = unsaved;
    if (!sent) return;
    unsaved = undefined;
    changed = false;
    show({ at: "saving" });
    try {
      await save(sent.content);
      show({ at: unsaved ? "waiting" : "saved" });
    } catch (error) {
      unsaved ??= sent;
      stopped = stops(error);
      show(changed && !stopped ? { at: "waiting" } : { at: "refused", error });
    }
  }

  return {
    dirty: () => unsaved !== undefined || running !== undefined,
    change(content: T) {
      unsaved = { content };
      changed = true;
      if (!stopped && !running) show({ at: "waiting" });
      soon();
    },
    async afterSaving<R>(work: () => Promise<R>): Promise<R | undefined> {
      await idle();
      while (unsaved && !stopped) {
        await hold(once);
        if (unsaved && !changed) return undefined;
      }
      return stopped ? undefined : hold(work);
    },
    async discardingUnsaved<R>(work: () => Promise<R>): Promise<R> {
      await idle();
      const done = await hold(work);
      unsaved = undefined;
      changed = false;
      stopped = false;
      clearTimeout(timer);
      show({ at: "saved" });
      return done;
    },
    goOn() {
      stopped = false;
      changed = unsaved !== undefined;
      show({ at: unsaved ? "waiting" : "saved" });
      soon();
    },
  };
}
