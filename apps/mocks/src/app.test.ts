import { expect, test } from "vitest";
import { app } from "./app.ts";

test("healthz reports ok", async () => {
  const res = await app.request("/healthz");
  expect(res.status).toBe(200);
  expect(await res.json()).toEqual({ status: "ok" });
});

const put = (path: string, body: unknown) =>
  app.request(path, {
    method: "PUT",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });

test("dns answers like a public resolver: quoted TXT values and the CNAME chain", async () => {
  const name = "_commerce-verification.shop.example.cz";
  const empty = await app.request(`/dns/query?name=${name}&type=TXT`);
  expect(await empty.json()).toEqual({ Status: 0 });

  const records = ["commerce-verification=abc"];
  expect(
    (await put("/dns/records", { name: `${name.toUpperCase()}.`, type: "TXT", records })).status,
  ).toBe(200);
  const got = await app.request(`/dns/query?name=${name}&type=16`);
  expect(await got.json()).toEqual({
    Status: 0,
    Answer: [{ name, type: 16, TTL: 60, data: '"commerce-verification=abc"' }],
  });

  await put("/dns/records", {
    name: "shop.example.cz",
    type: "CNAME",
    records: ["shops.localhost"],
  });
  await put("/dns/records", { name: "shops.localhost", type: "A", records: ["192.0.2.10"] });
  const chain = await app.request("/dns/query?name=shop.example.cz&type=A");
  expect(
    ((await chain.json()) as { Answer: { data: string }[] }).Answer.map((a) => a.data),
  ).toEqual(["shops.localhost.", "192.0.2.10"]);
});

test("certificates are valid only where a test said so", async () => {
  const status = async () => (await app.request("/certificates?host=shop.example.cz")).status;
  expect(await status()).toBe(404);
  await put("/certificates", { host: "shop.example.cz", valid: true });
  expect(await status()).toBe(200);
  await put("/certificates", { host: "shop.example.cz", valid: false });
  expect(await status()).toBe(404);
});

test("packeta widget mock: library entry point and a list that answers only the opener", async () => {
  const lib = await app.request("/packeta/library.js");
  expect(lib.headers.get("content-type")).toContain("javascript");
  expect(await lib.text()).toContain("window.Packeta = { Widget: { pick");

  const page = await app.request(
    "/packeta/widget?country=sk&origin=http%3A%2F%2Fcheckout.demo.localhost%3A8080",
  );
  const html = await page.text();
  expect(html).toContain("Z-BOX Bratislava");
  expect(html).not.toContain("Praha");
  expect(html).toContain('const target = "http://checkout.demo.localhost:8080"');
  // A non-origin (path, script) is never used as the postMessage target.
  const bad = await app.request("/packeta/widget?origin=javascript%3Aalert(1)");
  expect(await bad.text()).toContain("const target = null");
});

test("packeta map without the library: the page of the real widget and its message", async () => {
  const start = await app.request("/v6/");
  expect(start.status).toBe(200);
  expect(await start.text()).toContain("location.hash");
  const map = await (await app.request("/packeta/widget?message=v6&country=sk")).text();
  expect(map).toContain("Z-BOX Bratislava");
  expect(map).toContain("packetaWidgetMessage");
});

test("dns stub rejects malformed input", async () => {
  expect((await app.request("/dns/query?name=bad%20name&type=A")).status).toBe(400);
  expect((await app.request("/dns/query?name=x.cz&type=MX")).status).toBe(400);
  expect((await put("/dns/records", { name: "x.cz", type: "A", records: [1] })).status).toBe(400);
});

test("demo feeds and images are served by fixed name only", async () => {
  const feed = await app.request("/feeds/heureka-demo.xml");
  expect(feed.status).toBe(200);
  expect(await feed.text()).toContain("<SHOPITEM>");
  const img = await app.request("/images/demo/tee-ink.jpg");
  expect(img.headers.get("content-type")).toBe("image/jpeg");
  for (const bad of ["/feeds/..%2F..%2Fpackage.json", "/feeds/other.xml", "/images/demo/x.png"]) {
    expect((await app.request(bad)).status).toBe(404);
  }
  expect((await app.request("/images/demo/missing.jpg")).status).toBe(404);
});

test("the demo shop is served by fixed name only", async () => {
  const home = await app.request("/");
  expect(home.headers.get("content-type")).toContain("text/html");
  expect(await home.text()).toContain('"@type":"Organization"');
  const index = await app.request("/sitemap.xml");
  expect(index.headers.get("content-type")).toContain("xml");
  expect(await index.text()).toContain("http://mocks:4010/sitemap-products.xml");
  expect(await (await app.request("/sitemap-products.xml")).text()).toContain("/tricko-basic/");
  expect((await app.request("/sitemap-pages.xml")).status).toBe(200);
  expect(await (await app.request("/tricko-basic/")).text()).toContain("SK-TRICKO-BASIC");
  for (const bad of ["/index/", "/..%2Fpackage.json/", "/tricko-basic", "/sitemap-other.xml"]) {
    expect((await app.request(bad)).status, bad).toBe(404);
  }
});

test("fio API mock: scripted incoming payments in the statement format", async () => {
  const add = await app.request("/fio/_transactions", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      token: "mockToken123",
      transactions: [{ date: "2026-09-25", amount: 1290.5, vs: "100001", name: "Jan" }],
    }),
  });
  expect(add.status).toBe(200);
  const res = await app.request(
    "/fio/v1/rest/periods/mockToken123/2026-09-20/2026-09-30/transactions.json",
  );
  const body = (await res.json()) as {
    accountStatement: { transactionList: { transaction: Record<string, { value: unknown }>[] } };
  };
  const [tx] = body.accountStatement.transactionList.transaction;
  expect(tx?.column1?.value).toBe(1290.5);
  expect(tx?.column5?.value).toBe("100001");
  expect(typeof tx?.column22?.value).toBe("number");
  const outside = await app.request(
    "/fio/v1/rest/periods/mockToken123/2026-10-01/2026-10-02/transactions.json",
  );
  expect(
    (
      (await outside.json()) as {
        accountStatement: { transactionList: { transaction: unknown[] } };
      }
    ).accountStatement.transactionList.transaction,
  ).toEqual([]);
  const bad = await app.request("/fio/v1/rest/periods/x/2026-10-01/2026-10-02/transactions.json");
  expect(bad.status).toBe(400);
});
