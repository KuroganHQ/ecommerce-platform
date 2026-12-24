import { expect, test } from "vitest";
import { advise, judge, median, nearLimit, type PageResult } from "./budget.ts";

const ok: PageResult = {
  path: "/p/x",
  kind: "product",
  lcpMs: 1200,
  tbtMs: 0,
  cls: 0,
  jsGzip: 24_000,
  jsTransfer: 22_000,
  jsGzipWithRum: 29_000,
  thirdPartyOrigins: [],
  axe: [],
  cspViolations: [],
  missingTexts: [],
  subrequests: 2,
};

test("within budget passes; each breach is reported", () => {
  expect(judge(ok)).toEqual([]);
  expect(judge({ ...ok, lcpMs: 2100, jsGzip: 31 * 1024, subrequests: 26 })).toHaveLength(3);
  // The RUM-sampled visit counts too (A26).
  expect(judge({ ...ok, jsGzipWithRum: 30.5 * 1024 })).toEqual(["JS with RUM 30.5 kB gz > 30"]);
});

test("missing measurements fail instead of passing", () => {
  expect(
    judge({ ...ok, lcpMs: median([]), subrequests: Number.NaN, jsGzipWithRum: Number.NaN }),
  ).toEqual(["LCP not measured", "JS with RUM not measured", "calls not measured"]);
});

test("LCP over the 1.5 s target but within the 2 s limit warns instead of failing", () => {
  expect(judge({ ...ok, lcpMs: 1600 })).toEqual([]);
  expect(advise({ ...ok, lcpMs: 1600 })).toEqual(["LCP 1600 ms > target 1500"]);
  expect(advise(ok)).toEqual([]);
});

test("a run near or over any limit, or unmeasured, does not decide alone", () => {
  const run = { lcpMs: 1429, tbtMs: 0, cls: 0 };
  expect(nearLimit(run)).toBe(false);
  for (const over of [
    { lcpMs: 1700 },
    { lcpMs: 2100 },
    { tbtMs: 130 },
    { tbtMs: 400 },
    { cls: 0.045 },
    { lcpMs: Number.NaN },
  ])
    expect(nearLimit({ ...run, ...over }), JSON.stringify(over)).toBe(true);
});

test("an unmeasured run counts as the worst of the three, wherever it falls", () => {
  const { NaN: none } = Number;
  for (const runs of [
    [none, 1200, 2100],
    [1200, none, 2100],
    [2100, 1200, none],
  ])
    expect(median(runs)).toBe(2100);
  expect(median([1200, none, none])).toBeNaN();
});
