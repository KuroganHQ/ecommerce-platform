import { spawn } from "node:child_process";
import { createHmac, randomUUID } from "node:crypto";
import { once } from "node:events";
import { mkdtemp, stat } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterAll, afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";

const SIGNING_SECRET = "whsec_test";
const total = { amount_minor: 50900, currency: "CZK" };
let exchange;
let asked;
let platform;
let file;
let app;

const portOf = (server) => server.address().port;
async function listen(handler) {
  const server = createServer(handler).listen(0, "127.0.0.1");
  await once(server, "listening");
  return server;
}

beforeAll(async () => {
  platform = await listen((request, response) => {
    if (request.url === "/oauth/token") {
      response.writeHead(exchange.status).end(JSON.stringify(exchange.body));
      return;
    }
    asked.push(request.headers.authorization);
    response.end(JSON.stringify({ order: { number: "100172", total } }));
  });
});
afterAll(() => platform.close());

async function start() {
  const probe = await listen();
  const port = portOf(probe);
  probe.close();
  await once(probe, "close");
  const child = spawn("node", [path.join(import.meta.dirname, "server.mjs")], {
    env: {
      PATH: process.env.PATH,
      API_URL: `http://127.0.0.1:${portOf(platform)}`,
      CLIENT_ID: "id",
      CLIENT_SECRET: "ecs_test",
      SIGNING_SECRET,
      SHOPS_FILE: file,
      PORT: String(port),
    },
  });
  app = { child, url: `http://127.0.0.1:${port}`, log: "" };
  for (const stream of [child.stdout, child.stderr])
    stream.on("data", (text) => {
      app.log += text;
    });
  await vi.waitFor(() => expect(app.log).toContain("listening"), 5000);
}
async function stop() {
  app.child.kill();
  await once(app.child, "exit");
}

const agreed = (installation, key = "ecp_first") => ({
  status: 200,
  body: { access_token: key, shop_id: "shop", shop_name: "Lnen", installation_id: installation },
});
const refused = (status, code) => ({ status, body: { status, code } });
const install = () => fetch(`${app.url}/install?code=x`);
async function send(type, installation) {
  const event = { type, shop_id: "shop", installation_id: installation, data: { order_id: "1" } };
  const body = JSON.stringify(event);
  const time = Math.floor(Date.now() / 1000);
  const signature = createHmac("sha256", SIGNING_SECRET).update(`${time}.${body}`).digest("hex");
  const headers = { "x-signature": `t=${time},v1=${signature}`, "x-webhook-id": randomUUID() };
  return (await fetch(`${app.url}/webhooks`, { method: "POST", headers, body })).status;
}

beforeEach(async () => {
  asked = [];
  file = path.join(await mkdtemp(path.join(tmpdir(), "order-notes-")), "shops.json");
  await start();
});
afterEach(stop);

it("forgets a shop only for the installation it knows", async () => {
  exchange = agreed("second");
  await install();
  expect(await send("app.uninstalled", "first")).toBe(204);
  expect(await send("order.created", "second")).toBe(204);
  expect(await send("app.uninstalled", "second")).toBe(204);
  expect(await send("order.created", "second")).toBe(503);
});

it("still knows its shops after a restart, in a file that only its owner can read", async () => {
  exchange = agreed("first");
  await install();
  await stop();
  await start();
  expect(await send("order.created", "first")).toBe(204);
  expect(app.log).toContain("Lnen: order 100172 for 509 CZK");
  expect((await stat(file)).mode & 0o777).toBe(0o600);
});

it("asks for an order again later while it does not have the key of the shop", async () => {
  expect(await send("order.created", "first")).toBe(503);
  exchange = agreed("first");
  await install();
  expect(await send("order.created", "first")).toBe(204);
  expect(await send("order.created", "second")).toBe(503);
  exchange = agreed("second", "ecp_second");
  await install();
  expect(await send("order.created", "second")).toBe(204);
  expect(asked).toEqual(["Bearer ecp_first", "Bearer ecp_second"]);
});

it("blames the link only when the platform refuses the code", async () => {
  exchange = refused(400, "invalid_grant");
  const link = await install();
  expect(link.status).toBe(400);
  expect(await link.text()).toContain("The link has expired or was used already.");
  exchange = refused(401, "invalid_client");
  const setup = await install();
  expect(setup.status).toBe(500);
  const text = await setup.text();
  expect(text).toContain("the app is not set up correctly");
  expect(text).not.toContain("The link has expired");
  expect(app.log).toContain("invalid_client");
});
