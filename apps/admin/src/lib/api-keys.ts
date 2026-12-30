import type { Schemas } from "./api.ts";

export type Scope = Schemas["ApiScope"];
type Split<S> = S extends `${infer Area}:${infer Level}` ? { area: Area; level: Level } : never;
export type ScopeArea = Split<Scope>["area"];
export type ScopeLevel = Split<Scope>["level"];
export type Access = Partial<Record<ScopeArea, ScopeLevel>>;

export const SCOPE_AREAS: readonly {
  area: ScopeArea;
  levels: readonly ScopeLevel[];
  personal?: boolean;
}[] = [
  { area: "products", levels: ["read", "write"] },
  { area: "inventory", levels: ["read", "write"] },
  { area: "orders", levels: ["read", "write"], personal: true },
  { area: "customers", levels: ["read"], personal: true },
  { area: "discounts", levels: ["read", "write"] },
  { area: "content", levels: ["read", "write"] },
  { area: "themes", levels: ["read", "write"] },
];

export function scopesOf(access: Access): Scope[] {
  return SCOPE_AREAS.flatMap(({ area }) => {
    const level = access[area];
    return level ? [`${area}:${level}` as Scope] : [];
  });
}

/** What the scopes of a key allow, one level for each area: `write` includes `read`. */
export function accessOf(scopes: readonly string[]): Access {
  const access: Access = {};
  for (const { area, levels } of SCOPE_AREAS)
    for (const level of levels) if (scopes.includes(`${area}:${level}`)) access[area] = level;
  return access;
}

export const firstRequest = (api: string) =>
  `curl "${api}/admin/v1/products?limit=5" \\\n  -H "Authorization: Bearer ecp_..."`;
