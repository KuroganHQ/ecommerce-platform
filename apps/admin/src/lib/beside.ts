import { createEffect, untrack } from "solid-js";

export interface Moved {
  from: string;
  to: string;
}
export interface Beside<Place> {
  place: Place;
  onUnsaved: (unsaved: boolean) => void;
  onSaved: (moved?: Moved) => void;
}

export function useBeside<Place>(
  beside: () => Pick<Beside<Place>, "place" | "onUnsaved"> | undefined,
  editor: { ready: () => boolean; unsaved: () => boolean; goTo: (place: Place) => unknown },
) {
  let reached: Place | undefined;
  createEffect(() => {
    const place = beside()?.place;
    if (!place || place === reached || !editor.ready()) return;
    reached = place;
    queueMicrotask(() => untrack(() => editor.goTo(place)));
  });
  createEffect(() => beside()?.onUnsaved(editor.unsaved()));
}
