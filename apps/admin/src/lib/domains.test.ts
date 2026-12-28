import { describe, expect, it } from "vitest";
import type { Schemas } from "./api.ts";
import {
  checkProgress,
  explain,
  hostnameOf,
  leadsTo,
  pollEvery,
  unconnectedBareName,
} from "./domains.ts";

type Domain = Schemas["ShopDomain"];
const record = (status: Schemas["RecordStatus"]): Schemas["DomainRecord"] => ({
  purpose: "ownership",
  type: "TXT",
  name: "n",
  value: "v",
  status,
  found: [],
});
const own = (hostname: string, patch: Partial<Domain> = {}): Domain => ({
  hostname,
  market_id: "cz",
  is_main: false,
  is_platform: false,
  state: "working",
  unavailable: false,
  records: [record("ok")],
  checked_at: "2026-12-24T10:00:00Z",
  next_check_at: null,
  ...patch,
});
const platform = (patch: Partial<Domain> = {}) =>
  own("lnen.localhost", { is_platform: true, records: [], ...patch });

it("takes the host out of what the owner pasted", () => {
  for (const typed of ["www.lnen.cz", " WWW.Lnen.cz ", "https://www.lnen.cz/kontakt?x=1"])
    expect(hostnameOf(typed)).toBe("www.lnen.cz");
  expect(hostnameOf("www.kávička.sk")).toBe("www.xn--kvika-xqa42a.sk");
  expect(hostnameOf("not a name")).toBe("not a name");
});

describe("what a row says is true for the shop as it is", () => {
  it("before an own domain is the main one", () => {
    const all = [platform({ is_main: true }), own("www.lnen.cz")];
    expect(all.map((d) => explain(d, all))).toEqual(["isMain", "opensToo"]);
  });

  it("when the main domain works, the others lead to it, but an unproven one leads nowhere", () => {
    const typed = own("new.lnen.cz", { state: "waiting_dns", records: [record("missing")] });
    const all = [own("www.lnen.cz", { is_main: true }), platform(), typed];
    expect(all.map((d) => explain(d, all))).toEqual([
      "isMainWithOthers",
      "leadsToMain",
      "setRecords",
    ]);
    expect(leadsTo(typed, all)).toBeUndefined();
  });

  it("when the main domain stopped working, nothing leads to it", () => {
    const all = [own("www.lnen.cz", { is_main: true, state: "waiting_dns" }), platform()];
    expect(all.map((d) => explain(d, all))).toEqual(["mainBroken", "opensToo"]);
  });

  it("in a market of its own, and for a name that cannot be connected", () => {
    const sk = own("www.lnen.sk", { market_id: "sk", state: "waiting_certificate" });
    const lost = own("lost.cz", { state: "waiting_dns", unavailable: true });
    const all = [own("www.lnen.cz", { is_main: true }), sk, lost];
    expect(all.map((d) => explain(d, all))).toEqual([
      "isMain",
      "certificateComing",
      "isUnavailable",
    ]);
  });
});

it("says when the next check is, that one is running, late, or that they ended", () => {
  const now = Date.parse("2026-12-24T10:00:00Z");
  const at = (next: string | null, state: Domain["state"] = "waiting_dns") =>
    checkProgress(own("www.lnen.cz", { next_check_at: next, state }), now);
  expect(at("2026-12-24T10:05:00Z")).toBe("checkedNext");
  expect(at("2026-12-24T09:59:30Z")).toBe("checkingNow");
  expect(at("2026-12-24T09:50:00Z")).toBe("checkOverdue");
  expect(at(null)).toBe("checksEnded");
  expect(at(null, "working")).toBe("checkedWorking");
});

it("names the address without www only while the shop has not connected it", () => {
  const www = own("www.lnen.cz");
  expect(unconnectedBareName(www, [www])).toBe("lnen.cz");
  expect(unconnectedBareName(www, [www, own("lnen.cz")])).toBeUndefined();
  expect(unconnectedBareName(own("eshop.lnen.cz"), [])).toBeUndefined();
});

it("asks again while a check is due or running, slowly when it is late, and else not", () => {
  const now = Date.parse("2026-12-24T10:00:00Z");
  const every = (...all: Domain[]) => pollEvery(all, now);
  const running = own("www.lnen.cz", { next_check_at: "2026-12-24T09:59:55Z" });
  const late = own("www.lnen.cz", { next_check_at: "2026-12-24T09:50:00Z" });
  const waiting = own("www.lnen.cz", {
    state: "waiting_dns",
    next_check_at: "2026-12-24T10:05:00Z",
  });
  expect(every(running)).toBe(10_000);
  expect(every(waiting)).toBe(10_000);
  expect(every(late)).toBe(60_000);
  expect(every(late, waiting)).toBe(10_000);
  expect(every(platform(), own("www.lnen.cz"))).toBe(false);
  expect(every(own("www.lnen.cz", { state: "waiting_dns" }))).toBe(false);
  expect(every({ ...waiting, unavailable: true })).toBe(false);
});
