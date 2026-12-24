import { expect, test } from "vitest";
import { mainDomainRedirect } from "./main-domain.ts";

const site = { redirect_host: "www.lnen.example" };
const to = (url: string, method = "GET", s: object = site) =>
  mainDomainRedirect(s, method, new URL(url))?.headers.get("location") ?? null;

test("a page read moves to the main domain with its path, query and port", () => {
  const res = mainDomainRedirect(
    site,
    "GET",
    new URL("https://old.example/en/p/mug?size=1&x=%20a"),
  );
  expect([res?.status, res?.headers.get("location"), res?.headers.get("cache-control")]).toEqual([
    301,
    "https://www.lnen.example/en/p/mug?size=1&x=%20a",
    "no-store",
  ]);
  expect(to("http://old.example:8080/feeds/cz/heureka.xml", "HEAD")).toBe(
    "http://www.lnen.example:8080/feeds/cz/heureka.xml",
  );
  expect(to("https://old.example//evil.example/")).toBe("https://www.lnen.example//evil.example/");
});

test("everything else is answered where it was asked", () => {
  expect(to("https://old.example/", "POST")).toBeNull();
  expect(to("https://old.example/_p/cart")).toBeNull();
  expect(to("https://old.example/_edge/healthz")).toBeNull();
  expect(to("https://old.example/", "GET", {})).toBeNull();
  expect(to("https://old.example/", "GET", { ...site, preview: { revision: 1 } })).toBeNull();
});
