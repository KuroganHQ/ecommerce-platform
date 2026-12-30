import { createQuery } from "@tanstack/solid-query";
import { createEffect, createMemo } from "solid-js";
import { api, hasRole, type Role, type Schemas, setTenantId, tenantId, unwrap } from "./api.ts";
import type { Access } from "./nav.ts";
import { claims } from "./session.ts";

export type Membership = Schemas["Membership"];

/** `/admin/v1/me`: the user and the shops they belong to. */
export function useMe() {
  return createQuery(() => ({
    queryKey: ["me", claims()?.sub],
    queryFn: () => unwrap(api.GET("/admin/v1/me")),
    staleTime: 60_000,
  }));
}

/**
 * The membership of the selected tenant. Falls back to the first membership when the stored
 * tenant is not (or no longer) one of the user's.
 */
export function useMembership() {
  const me = useMe();
  const current = createMemo<Membership | undefined>(() => {
    const list = me.data?.memberships ?? [];
    return list.find((m) => m.tenant_id === tenantId()) ?? list[0];
  });
  createEffect(() => {
    const m = current();
    if (m && m.tenant_id !== tenantId()) setTenantId(m.tenant_id);
  });
  const can = (min: Role) => hasRole(current()?.role, min);
  const role = createMemo(() => current()?.role);
  const superadmin = createMemo(() => me.data?.is_superadmin === true);
  const searchConsole = createMemo(() => me.data?.search_console === true);
  const themeGithub = createMemo(() => me.data?.theme_github === true);
  const access = (): Access => ({
    role: role(),
    superadmin: superadmin(),
    searchConsole: searchConsole(),
  });
  return { me, current, can, access, themeGithub };
}

/** Query keys are namespaced by tenant so switching shops never shows stale data. */
export function tenantKey(...parts: unknown[]): unknown[] {
  // The user is part of the key too: a late response of a previous account can never be read
  // by the next one, even if it lands after the cache was cleared.
  return ["t", claims()?.sub, tenantId(), ...parts];
}

export function isSameShop(key: readonly unknown[] | undefined): boolean {
  return tenantKey().every((part, i) => key?.[i] === part);
}

export function keepRowsOfSameShop<T>(
  rows: T | undefined,
  query: { queryKey: readonly unknown[] } | undefined,
): T | undefined {
  return isSameShop(query?.queryKey) ? rows : undefined;
}
