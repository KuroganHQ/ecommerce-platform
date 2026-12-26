import { expect, test, vi } from "vitest";
import { emailFilter, emailsAsked, logAsked, logFilter } from "./log-filter.ts";

vi.hoisted(() => Object.assign(globalThis, { document: { documentElement: {} } }));

test("an old link into the activity log still says who, where and when", () => {
  const filter = logFilter({ who: "u1", area: "orders", from: "2026-07-01", to: "2026-07-31" });
  expect(filter).toEqual({ who: ["u1"], area: ["orders"], from: "2026-07-01", to: "2026-07-31" });
  expect(logAsked(filter)).toEqual({
    actor: ["u1"],
    area: ["orders"],
    from: new Date("2026-07-01T00:00").toISOString(),
    to: new Date("2026-08-01T00:00").toISOString(),
  });
  expect(logAsked(logFilter({ area: "nowhere" }))).toEqual({});
});

test("emails are searched by the recipient and narrowed by kind", () => {
  const filter = emailFilter({ q: "jana", template: ["campaign", "spam"], stream: "marketing" });
  expect(filter).toEqual({ q: "jana", template: ["campaign"], stream: "marketing" });
  expect(emailsAsked(filter)).toEqual({
    to: "jana",
    template: ["campaign"],
    stream: "marketing",
  });
});
