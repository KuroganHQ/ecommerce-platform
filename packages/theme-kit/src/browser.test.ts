import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { chromium } from "playwright";
import { expect, test } from "vitest";
import { freshSubrequests } from "./browser.ts";

test("reading the calls of a fresh render always finishes", { timeout: 30_000 }, async () => {
  const server = createServer((_req, res) =>
    res
      .writeHead(200, { "content-type": "text/html", "x-edge-subrequests": "3" })
      .end("<!doctype html><title>Shop</title><p>Text</p>"),
  );
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const url = `http://127.0.0.1:${(server.address() as AddressInfo).port}/`;
  const browser = await chromium.launch();
  try {
    const visitors = Array.from({ length: 4 }, async () => {
      const calls: number[] = [];
      for (let i = 0; i < 12; i++) {
        const context = await browser.newContext();
        const page = await context.newPage();
        await page.goto(url);
        calls.push(await freshSubrequests(page, url));
        await context.close();
      }
      return calls;
    });
    expect((await Promise.all(visitors)).flat()).toEqual(Array(48).fill(3));
  } finally {
    await browser.close();
    server.close();
  }
});
