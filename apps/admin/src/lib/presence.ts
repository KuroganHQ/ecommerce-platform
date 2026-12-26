import { onCleanup } from "solid-js";
import { tenantId } from "./api.ts";

export function usePresence() {
  let open = true;
  onCleanup(() => {
    open = false;
  });
  return () => {
    const shop = tenantId();
    return () => open && shop === tenantId();
  };
}
