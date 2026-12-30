import { type ChildProcess, spawn, spawnSync } from "node:child_process";
import { createHmac } from "node:crypto";
import { once } from "node:events";
import { type AddressInfo, createServer } from "node:net";
import path from "node:path";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";

const SECRET = "whsec_test";
const SAMPLES = path.join(import.meta.dirname, "../samples/webhooks");
const LANGUAGES = [
  { name: "TypeScript", run: () => ["node", "receiver.ts"] },
  { name: "PHP", run: (port: number) => ["php", "-S", `127.0.0.1:${port}`, "receiver.php"] },
  { name: "Python", run: () => ["python3", "receiver.py"] },
];

async function freePort(): Promise<number> {
  const probe = createServer().listen(0, "127.0.0.1");
  await once(probe, "listening");
  const { port } = probe.address() as AddressInfo;
  probe.close();
  await once(probe, "close");
  return port;
}

const now = () => Math.floor(Date.now() / 1000);
const BODY = '{"id":"evt_1","type":"order.paid","data":{"number":"20260042","name":"Jiří"}}';

function sign(time: number, body: string) {
  const signature = createHmac("sha256", SECRET).update(`${time}.${body}`).digest("hex");
  return `t=${time},v1=${signature}`;
}

const missing = LANGUAGES.filter(
  ({ run }) => !process.env.CI && spawnSync(run(0)[0] ?? "", ["--version"]).status !== 0,
);
describe.each(missing)("the $name receiver", ({ run }) => {
  it.skip(`needs ${run(0)[0]}, which is not installed here`, () => undefined);
});

describe.each(LANGUAGES.filter((l) => !missing.includes(l)))("the $name receiver", ({ run }) => {
  let server: ChildProcess;
  let port: number;
  const send = (signature: string | undefined, body = BODY) =>
    fetch(`http://127.0.0.1:${port}/`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "X-Webhook-Id": "0199f3a2-7c1e-7d40-9b5a-3f2e8c6d1a70",
        ...(signature !== undefined && { "X-Signature": signature }),
      },
      body,
    }).then((r) => r.status);

  beforeAll(async () => {
    port = await freePort();
    const [command = "", ...args] = run(port);
    server = spawn(command, args, {
      cwd: SAMPLES,
      env: { ...process.env, WEBHOOK_SECRET: SECRET, PORT: String(port) },
      stdio: "ignore",
      detached: true,
    });
    await vi.waitFor(() => send(undefined), { timeout: 10_000, interval: 100 });
  }, 15_000);
  afterAll(() => {
    if (server.pid) process.kill(-server.pid);
  });

  it("takes a genuine delivery", async () => {
    expect(await send(sign(now(), BODY))).toBe(204);
  });

  it("refuses another body, another signature, an old time and no signature", async () => {
    expect(await send(sign(now(), BODY), BODY.replace("paid", "created"))).toBe(401);
    expect(await send(sign(now(), BODY).replace(/.$/, (c) => (c === "0" ? "1" : "0")))).toBe(401);
    expect(await send(sign(now() - 600, BODY))).toBe(401);
    expect(await send("")).toBe(401);
    expect(await send("t=,v1=")).toBe(401);
    expect(await send(undefined)).toBe(401);
  });
});
