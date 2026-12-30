import { expect, test } from "vitest";
import standard from "../../../../themes/conversion/theme.tokens.json" with { type: "json" };
import type { Schemas } from "./api.ts";
import {
  aiReview,
  builtVersions,
  chainSteps,
  colorSections,
  componentsPage,
  diffLines,
  hexOf,
  isPagePath,
  newestOther,
  otherDesigns,
  outdated,
  parseReport,
  previewMark,
  previousVersion,
  runPhase,
  runTone,
  shopOfPreview,
  slowPages,
  startedFrom,
  statusTone,
  tokenErrors,
  tokenGroups,
  waitingVersion,
} from "./themes.ts";

test("knows the pages that show the components of a theme", () => {
  expect(componentsPage("/#components-2")).toBe("2");
  expect(componentsPage("/")).toBeUndefined();
  expect(componentsPage("/p/components-2")).toBeUndefined();
});

test("parses the builder report defensively", () => {
  const r = parseReport({
    pipeline: "full",
    failures: ["budget /p/x: JS 58.6 kB gz > 30", 3],
    steps: [
      { name: "lint", status: "passed", ms: 40 },
      {
        name: "budget",
        status: "failed",
        pages: [
          {
            path: "/p/x",
            lcp_ms: 1350,
            tbt_ms: 0,
            cls: 0.01,
            js_gzip: 60_000,
            js_gzip_with_rum: 61_440,
            calls: 3,
            axe: [{ id: "color-contrast", impact: "serious" }],
            failures: ["JS 58.6 kB gz > 30"],
          },
        ],
      },
      { name: "smoke", status: "weird" },
    ],
  });
  expect(r.failures).toEqual(["budget /p/x: JS 58.6 kB gz > 30"]);
  expect(r.steps.map((s) => s.status)).toEqual(["passed", "failed", "skipped"]);
  expect(r.pages[0]).toMatchObject({
    lcpMs: 1350,
    jsKb: 58.6,
    jsRumKb: 60,
    axe: ["color-contrast"],
  });
  expect(parseReport(null)).toEqual({ pipeline: "", steps: [], pages: [], failures: [] });
});

test("a page over the speed target is named with its time and the target", () => {
  const pages = [
    { path: "/", kind: "home", lcp_ms: 1400 },
    { path: "/c/x", kind: "category", lcp_ms: 1501, missed_lcp_target_ms: 1500 },
    { path: "/p/x", kind: "product", lcp_ms: 1720, missed_lcp_target_ms: 1500 },
  ];
  expect(slowPages(parseReport({ steps: [{ name: "budget", pages }] }))).toEqual([
    { kind: "category", seconds: 1.51, target: 1.5 },
    { kind: "product", seconds: 1.72, target: 1.5 },
  ]);
});

test("token editor validation mirrors the A6 allowlist", () => {
  const t = tokenGroups({
    colors: { buy: "#ff8800", bg: "oklch(0.97 0.003 250)", evil: "url(x)", n: 3 },
    fonts: { sans: "system-ui, sans-serif" },
    radius: { md: "0.5rem", bad: "1em" },
  });
  expect(Object.keys(t.colors)).toEqual(["buy", "bg", "evil"]);
  expect(tokenErrors(t)).toEqual({ "colors.evil": "color", "radius.bad": "length" });
  expect(hexOf("#ff8800")).toBe("#ff8800");
  expect(hexOf("oklch(1 0 0)")).toBeUndefined();
  expect(statusTone("failed")).toBe("error");
  expect(statusTone("building")).toBe("info");
  expect(statusTone("ready")).toBe("turn");
});

test("tags unified diff lines and run statuses", () => {
  const d =
    "--- a/src/x.astro\n+++ b/src/x.astro\n@@ -1,2 +1,2 @@\n <h1>x</h1>\n-<p>a</p>\n+<p>b</p>\nBinary file public/a.png: 1 → 2 bytes\n";
  expect(diffLines(d).map((l) => l.kind)).toEqual([
    "file",
    "file",
    "hunk",
    "ctx",
    "del",
    "add",
    "file",
  ]);
  expect(diffLines("")).toEqual([]);
  expect(runTone("running")).toBe("info");
  expect(runTone("succeeded")).toBe("turn");
  expect(runTone("accepted")).toBe("success");
  expect(runTone("discarded")).toBe("neutral");
});

const now = new Date("2026-12-23T12:00:00Z");
const version = (
  number: number,
  status: string,
  more: Partial<Schemas["RevisionSummary"]> = {},
): Schemas["RevisionSummary"] => ({
  id: `v${number}`,
  number,
  status,
  origin: "custom",
  change: "tokens",
  created_by: "owner",
  created_at: "2026-12-23T10:00:00Z",
  status_changed_at: "2026-12-23T10:00:00Z",
  published_at: status === "published" || status === "superseded" ? "2026-12-20T10:00:00Z" : null,
  active: status === "published",
  has_source: true,
  failures: [],
  ...more,
});
const waiting = (
  items: Schemas["RevisionSummary"][],
  runs: { revision_id?: string | null; status: string }[] = [],
) => waitingVersion(items, runs, now)?.number;

test("the version waiting for the owner is the newest one made after the last publishing", () => {
  expect(waiting([version(1, "published")])).toBeUndefined();
  expect(waiting([version(3, "building"), version(2, "ready"), version(1, "published")])).toBe(3);
  expect(waiting([version(2, "ready"), version(1, "published")])).toBe(2);
});

test("going back leads to the version that was live last, whatever its number", () => {
  const at = (number: number, status_changed_at: string) =>
    version(number, "superseded", { status_changed_at });
  const items = [
    version(5, "published"),
    version(4, "ready"),
    at(3, "2026-12-01T10:00:00Z"),
    at(2, "2026-12-20T10:00:00Z"),
  ];
  expect(previousVersion(items)?.number).toBe(2);
  expect(previousVersion([version(1, "published")])).toBeUndefined();
});

test("a theme tried before the live version changed has to be prepared again", () => {
  const live = version(3, "published");
  const tried = (status: string, parent_id: string) =>
    version(2, status, { change: "preset", preset: "atelier", parent_id });
  expect(outdated(tried("ready", "v3"), live)).toBe(false);
  expect(outdated(tried("ready", "v1"), live)).toBe(true);
  expect(outdated(tried("ready", "v3"), live, tried("ready", "v3").id)).toBe(true);
  expect(outdated(tried("superseded", "v1"), live)).toBe(false);
  expect(outdated(version(2, "ready", { parent_id: "v1" }), live)).toBe(false);
});

test("a version with the new sections made from an older state is prepared again as such", () => {
  const live = version(3, "published");
  const made = (parent_id: string) => version(2, "ready", { change: "components", parent_id });
  expect(outdated(made("v3"), live)).toBe(false);
  expect(outdated(made("v1"), live)).toBe(true);
  expect(outdated(made("v3"), live, "v2")).toBe(true);
  expect(outdated(version(2, "ready", { change: "upload", parent_id: "v1" }), live)).toBe(false);
});

test("a version older than one that was already live does not wait after going back", () => {
  expect(
    waiting([
      version(4, "superseded"),
      version(3, "ready"),
      version(2, "published"),
      version(1, "superseded"),
    ]),
  ).toBeUndefined();
});

test("an AI version waits only once its edit was accepted", () => {
  const items = [
    version(3, "ready", { change: "ai" }),
    version(2, "ready"),
    version(1, "published"),
  ];
  expect(waiting(items)).toBe(2);
  expect(waiting(items, [{ revision_id: "v3", status: "succeeded" }])).toBe(2);
  expect(waiting(items, [{ revision_id: "v3", status: "accepted" }])).toBe(3);
});

test("a failed version is reported for a day", () => {
  const failed = (at: string) => [
    version(2, "failed", { status_changed_at: at }),
    version(1, "published"),
  ];
  expect(waiting(failed("2026-12-23T10:00:00Z"))).toBe(2);
  expect(waiting(failed("2026-12-21T10:00:00Z"))).toBeUndefined();
});

test("colours are sorted into sections, unknown ones last under their own name", () => {
  expect(
    colorSections({ rating: "#1", "buy-hover": "#2", buy: "#3", glow: "#4", panel: "#5" }),
  ).toEqual([
    { section: "main", keys: ["buy", "buy-hover"] },
    { section: "signals", keys: ["rating"] },
    { section: "footer", keys: ["panel"] },
    { section: "other", keys: ["glow"] },
  ]);
});

test("every colour of the standard theme has a place and a name in the look editor", () => {
  expect(colorSections(standard.colors).map((s) => s.section)).not.toContain("other");
});

test("a checked AI version shows the state of its edit until that is accepted", () => {
  const ai = version(3, "ready", { change: "ai" });
  const run = (status: string) => [{ revision_id: "v3", status }];
  expect(aiReview(ai, run("succeeded"))).toBe("succeeded");
  expect(aiReview(ai, run("discarded"))).toBe("discarded");
  expect(aiReview(ai, run("accepted"))).toBeUndefined();
  expect(aiReview(version(3, "superseded", { change: "ai" }), run("succeeded"))).toBeUndefined();
  expect(aiReview(version(3, "ready"), [])).toBeUndefined();
});

test("an AI version whose request is not in the list does not count as accepted", () => {
  expect(aiReview(version(3, "ready", { change: "ai" }), [])).toBe("unknown");
});

test("the address beside the picture is the shop the preview shows", () => {
  expect(shopOfPreview("https://preview-12--shop.example/?preview_token=x")).toBe(
    "https://shop.example",
  );
  expect(shopOfPreview("http://preview-3--lnen.localhost:64080/?preview_token=x")).toBe(
    "http://lnen.localhost:64080",
  );
});

const step = (tool: string, at: string, ok = true) => ({ tool, ok, at: `2026-12-23T10:${at}Z` });
const aiVersion = (number: number, status: string, changed: string, built = true) =>
  version(number, status, {
    change: "ai",
    artifact_id: built ? `a${number}` : null,
    created_at: "2026-12-23T10:01:00Z",
    status_changed_at: `2026-12-23T10:${changed}Z`,
  });
const wrote = step("write_file", "00:50");

test.each([
  ["queued", undefined, [], [], "waiting"],
  ["running", undefined, [], [], "reading"],
  ["running", undefined, [step("read_file", "00:40")], [], "reading"],
  ["running", undefined, [wrote], [], "changing"],
  ["running", undefined, [step("delete_file", "00:50")], [], "changing"],
  ["running", undefined, [step("replace_in_file", "00:50")], [], "changing"],
  ["running", "v2", [wrote], [], "building"],
  ["running", "v2", [wrote], [aiVersion(2, "draft", "01:00", false)], "building"],
  ["running", "v2", [wrote], [aiVersion(2, "building", "01:05", false)], "building"],
  ["running", "v2", [wrote], [aiVersion(2, "checking", "01:10")], "checking"],
  ["running", "v2", [wrote], [aiVersion(2, "failed", "02:30")], "checking"],
  [
    "running",
    "v2",
    [wrote, step("run_checks", "02:33", false)],
    [aiVersion(2, "failed", "02:30")],
    "changing",
  ],
  [
    "running",
    "v2",
    [step("run_checks", "02:33", false), step("read_file", "02:50")],
    [aiVersion(2, "failed", "02:30")],
    "reading",
  ],
  [
    "running",
    "v2",
    [wrote, step("run_checks", "02:33")],
    [aiVersion(2, "ready", "02:30")],
    "checking",
  ],
  ["running", undefined, [wrote, step("quick_check", "00:55", false)], [], "changing"],
  [
    "running",
    "v2",
    [step("run_checks", "02:33"), step("replace_in_file", "02:50")],
    [aiVersion(2, "checking", "02:30")],
    "changing",
  ],
  [
    "running",
    "v2",
    [wrote, step("run_checks", "02:33")],
    [aiVersion(2, "checking", "02:40")],
    "checking",
  ],
  [
    "running",
    "v2",
    [step("run_checks", "02:33"), step("full_check", "03:03", false)],
    [aiVersion(2, "failed", "03:00")],
    "changing",
  ],
  [
    "running",
    "v2",
    [step("run_checks", "02:33"), step("full_check", "03:03")],
    [aiVersion(2, "ready", "03:00")],
    "checking",
  ],
] as const)("an AI edit that is %s with version %s: %#", (status, id, steps, versions, phase) => {
  expect(runPhase({ status, revision_id: id }, steps, versions)).toBe(phase);
});

test("the built versions of an AI edit are its own, newest first", () => {
  const run = { created_at: "2026-12-23T10:00:30Z", revision_number: 4 };
  const before = version(2, "ready", {
    change: "ai",
    artifact_id: "a2",
    created_at: "2026-12-23T10:00:00Z",
  });
  const first = aiVersion(3, "failed", "02:30");
  const built = (...items: Schemas["RevisionSummary"][]) =>
    builtVersions(run, items).map((v) => v.number);

  expect(builtVersions({ ...run, revision_number: null }, [before])).toEqual([]);
  expect(built(before, aiVersion(4, "building", "03:00", false))).toEqual([]);
  expect(built(aiVersion(4, "building", "03:00", false), first, before)).toEqual([3]);
  expect(built(before, first, aiVersion(4, "checking", "03:10"))).toEqual([4, 3]);
  expect(built(aiVersion(5, "checking", "04:00"), first, before)).toEqual([3]);
  expect(built(version(4, "ready", { artifact_id: "a4", created_at: run.created_at }))).toEqual([]);
});

test.each([
  ["ready", "running", "passed"],
  ["ready", "succeeded", "passed"],
  ["published", "accepted", "passed"],
  ["superseded", "accepted", "passed"],
  ["ready", "cancelled", "passed"],
  ["checking", "running", "running"],
  ["failed", "running", "running"],
  ["failed", "succeeded", "failed"],
  ["failed", "failed", "failed"],
  ["failed", "cancelled", "failed"],
  ["checking", "cancelled", "failed"],
])("a version that is %s in an edit that is %s is marked %s", (version, run, mark) => {
  expect(previewMark(version, run)).toBe(mark);
});

test("the newest version beside the live one is any newer or older one that no other card shows", () => {
  const live = version(2, "published", { active: true });
  const older = version(1, "superseded", { artifact_id: "a1" });
  expect(newestOther([live], [])).toBeUndefined();
  expect(newestOther([live, older], [], now)).toMatchObject({
    version: { number: 1 },
    mark: "passed",
    next: "preview",
  });
  expect(newestOther([version(3, "ready"), live, older], [], now), "it waits above").toBe(
    undefined,
  );
  const old = "2020-01-01T00:00:00Z";
  expect(
    newestOther([version(3, "failed", { status_changed_at: old }), live], [], now),
  ).toMatchObject({ version: { number: 3 }, mark: "failed", next: "checks" });
});

test("a version of an AI edit opens itself, like every other version", () => {
  const items = [
    version(3, "ready", { change: "ai", artifact_id: "a3" }),
    version(2, "published", { active: true }),
  ];
  const run = (status: string) => [{ revision_id: items[0]?.id, status }];
  expect(newestOther(items, run("succeeded"), now)).toMatchObject({
    mark: "passed",
    next: "preview",
  });
  const building = [version(3, "building", { change: "ai" }), ...items.slice(1)];
  expect(newestOther(building, run("running"), now)).toMatchObject({
    mark: "running",
    next: "checks",
  });
});

const runOf = (id: string, chain_id: string, continues_run_id?: string) => ({
  id,
  chain_id,
  continues_run_id,
});

test("the steps of a design are listed oldest first and say where the owner went back", () => {
  const runs = [
    runOf("d", "a", "a"),
    runOf("x", "x"),
    runOf("c", "a", "b"),
    runOf("b", "a", "a"),
    runOf("a", "a"),
  ];
  expect(chainSteps(runs, "a").map((s) => [s.number, s.run.id, s.branchedFrom])).toEqual([
    [1, "a", undefined],
    [2, "b", undefined],
    [3, "c", undefined],
    [4, "d", 1],
  ]);
  expect(chainSteps(runs, undefined)).toEqual([]);
});

test("other designs are listed once, by their newest step", () => {
  const runs = [runOf("d", "c", "c"), runOf("c", "c"), runOf("b", "a", "a"), runOf("a", "a")];
  expect(otherDesigns(runs, undefined).map((r) => r.id)).toEqual(["d", "b"]);
  expect(otherDesigns(runs, "c").map((r) => r.id)).toEqual(["b"]);
});

test("a step without a version of its own shows the one it started from", () => {
  const made = (id: string, from: string | undefined, revision_number: number | null) => ({
    ...runOf(id, "a", from),
    created_at: "2026-01-01T00:00:00Z",
    revision_number,
  });
  const ai = (number: number) => version(number, "failed", { change: "ai", artifact_id: "x" });
  const runs = [
    made("e", "d", null),
    made("d", "b", null),
    made("c", "a", 3),
    made("b", "a", 2),
    made("a", undefined, null),
  ];
  const steps = chainSteps(runs, "a");
  const versions = [ai(3), ai(2)];
  const from = (n: number) => startedFrom(steps[n - 1]?.run, steps, versions);
  expect(from(5)).toEqual({ version: ai(2), number: 2 });
  expect(from(4)).toEqual({ version: ai(2), number: 2 });
  expect(from(2), "the first step had no version either").toBeUndefined();
  expect(from(1)).toBeUndefined();
});

test("the page a preview says it shows is a path of the shop and nothing else", () => {
  for (const path of ["/", "/c/tricka", "/sk/p/tricko-basic", "/pages/o-n%C3%A1s"])
    expect(isPagePath(path), path).toBe(true);
  for (const path of ["//evil.example", "https://evil.example", "/a b", "/x?y=1", "", 1, null])
    expect(isPagePath(path), String(path)).toBe(false);
});
