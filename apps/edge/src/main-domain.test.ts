import { expect, test } from "vitest";
import { mainDomainRedirect } from "./main-domain.ts";
import type { Site } from "./sites.ts";

type Resolve = Parameters<typeof mainDomainRedirect>[3];

const site = { redirect_host: "www.lnen.example", locale: "cs", locales: ["cs", "en"] };
const works = async () => ({});
const to = async (url: string, method = "GET", s: Partial<Site> = {}, main: Resolve = works) =>
  (await mainDomainRedirect({ ...site, ...s }, method, new URL(url), main))?.headers.get(
    "location",
  ) ?? null;

test("a page read moves to the main domain with its path, query and port", async () => {
  const res = await mainDomainRedirect(
    site,
    "GET",
    new URL("https://old.example/en/p/mug?size=1&x=%20a"),
    works,
  );
  expect([res?.status, res?.headers.get("location"), res?.headers.get("cache-control")]).toEqual([
    301,
    "https://www.lnen.example/en/p/mug?size=1&x=%20a",
    "no-store",
  ]);
  expect(await to("http://old.example:8080/feeds/cz/heureka.xml", "HEAD")).toBe(
    "http://www.lnen.example:8080/feeds/cz/heureka.xml",
  );
  expect(await to("https://old.example//evil.example/")).toBe(
    "https://www.lnen.example//evil.example/",
  );
});

test("everything else is answered where it was asked", async () => {
  expect(await to("https://old.example/", "POST")).toBeNull();
  expect(await to("https://old.example/_p/cart")).toBeNull();
  expect(await to("https://old.example/_edge/healthz")).toBeNull();
  expect(await to("https://old.example/", "GET", { redirect_host: undefined })).toBeNull();
  expect(
    await to("https://old.example/", "GET", { preview: { revision: 1, expiresAt: 0 } }),
  ).toBeNull();
});

test("the main domain has to answer for itself", async () => {
  const stay = (main: Resolve) => to("https://old.example/", "GET", {}, main);
  expect(await stay(async () => null)).toBeNull();
  expect(await stay(async () => ({ redirect_host: "old.example" }))).toBeNull();
  expect(await stay(() => Promise.reject(new Error("api down")))).toBeNull();
});
