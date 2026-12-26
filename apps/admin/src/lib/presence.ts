import { createSignal, onCleanup } from "solid-js";
import { tenantId } from "./api.ts";

export function usePresence() {
  const [place, setPlace] = createSignal({});
  const moveOn = () => setPlace({});
  onCleanup(moveOn);
  const presence = () => {
    const [shop, from] = [tenantId(), place()];
    return () => place() === from && tenantId() === shop;
  };
  return Object.assign(presence, { moveOn });
}

export type Presence = ReturnType<typeof usePresence>;
