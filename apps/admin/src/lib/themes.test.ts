import { expect, test } from "vitest";
import type { Schemas } from "./api.ts";
import {
  aiReview,
  colorSections,
  diffLines,
  hexOf,
  parseReport,
  runTone,
  shopOfPreview,
  statusTone,
  tokenErrors,
  tokenGroups,
  waitingVersion,
} from "./themes.ts";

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
  expect(statusTone("ready")).toBe("warning");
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
  expect(runTone("succeeded")).toBe("warning");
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
