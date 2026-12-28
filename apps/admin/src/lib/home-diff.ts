import type { Schemas } from "./api.ts";
import { ordered } from "./home-page.ts";

export type HomeContent = Pick<Schemas["HomeEditor"], "hero" | "sections">;
export type Difference = "added" | "removed" | "moved" | "changed";
type Section = HomeContent["sections"][number];

function longestRun(positions: readonly number[]): Set<number> {
  const runs: number[][] = [];
  for (const [i, at] of positions.entries()) {
    const before = runs.slice(0, i).filter((run) => (run.at(-1) ?? -1) < at);
    runs.push([...before.reduce((a, b) => (b.length >= a.length ? b : a), []), at]);
  }
  return new Set(runs.reduce((a, b) => (b.length >= a.length ? b : a), []));
}

export function homeDifferences(tested: HomeContent, live: HomeContent) {
  const [now, before] = [tested, live].map((page) => page.sections.filter((s) => !s.hidden)) as [
    Section[],
    Section[],
  ];
  const place = (s: Section) => before.findIndex((x) => x.id === s.id);
  const inPlace = longestRun(now.map(place).filter((at) => at >= 0));
  const compared = now.map((section, i) => {
    const was = place(section);
    const old = before[was];
    const how: Difference[] = [];
    if (!old) how.push("added");
    else {
      if (!inPlace.has(was)) how.push("moved");
      if (ordered(section) !== ordered(old)) how.push("changed");
    }
    return { section, how, at: i + 2 };
  });
  const gone = before
    .map((section, i) => ({ section, how: ["removed"] as Difference[], at: i + 2 }))
    .filter(({ section }) => !now.some((x) => x.id === section.id));
  return {
    hero: ordered(tested.hero) !== ordered(live.hero),
    sections: [...compared.filter(({ how }) => how.length > 0), ...gone],
  };
}
