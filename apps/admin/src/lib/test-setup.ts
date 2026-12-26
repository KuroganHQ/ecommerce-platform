import type { Schemas } from "./api.ts";
import type { HeroInput } from "./experiments.ts";
import { homeDifferences } from "./home-diff.ts";

export type Planned =
  | { kind: "home"; home: Schemas["HomeEditor"] }
  | { kind: "hero"; texts: HeroInput }
  | { kind: "theme"; version: string }
  | { kind: "prepared"; homeChanged?: boolean };

interface ShopState {
  tests: readonly Schemas["Experiment"][] | undefined;
  cookiePageReady: boolean | undefined;
}

const NEEDS = {
  running: { href: undefined, later: true },
  cookies: { href: "/content/legal", later: true },
  noDraft: { href: "/home-page", later: false },
  sameHome: { href: "/home-page", later: false },
  homeChanged: { href: "/home-page", later: false },
  noText: { href: undefined, later: false },
  missingText: { href: undefined, later: false },
  noVersion: { href: "/themes", later: false },
} as const;
type NeedKey = keyof typeof NEEDS;
export interface Need {
  key: NeedKey;
  href: string | undefined;
  later: boolean;
}

function changeNeeds(plan: Planned): NeedKey | undefined {
  switch (plan.kind) {
    case "home": {
      const { draft } = plan.home;
      if (!draft) return "noDraft";
      const { hero, sections } = homeDifferences(draft, plan.home);
      return hero || sections.length > 0 ? undefined : "sameHome";
    }
    case "hero":
      if ("missing" in plan.texts) return "missingText";
      return plan.texts.copy ? undefined : "noText";
    case "theme":
      return plan.version ? undefined : "noVersion";
    case "prepared":
      return plan.homeChanged ? "homeChanged" : undefined;
  }
}

export function stillNeeded(plan: Planned, shop: ShopState): Need[] {
  const running = shop.tests?.find((t) => t.status === "running");
  const change = changeNeeds(plan);
  return [
    ...(running
      ? [{ key: "running", ...NEEDS.running, href: `/experiments/${running.id}` } as const]
      : []),
    ...(shop.cookiePageReady === false ? [{ key: "cookies", ...NEEDS.cookies } as const] : []),
    ...(change ? [{ key: change, ...NEEDS[change] }] : []),
  ];
}
