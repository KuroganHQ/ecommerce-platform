import { createHmac, timingSafeEqual } from "node:crypto";
import { createServer } from "node:http";

const SECRET = process.env.WEBHOOK_SECRET ?? "";
const MAX_AGE_SECONDS = 300;

function isGenuine(header: string, rawBody: Buffer): boolean {
  const [, time, signature] = /^t=(\d+),v1=([0-9a-f]{64})$/.exec(header) ?? [];
  if (!time || !signature) return false;
  if (Math.abs(Date.now() / 1000 - Number(time)) > MAX_AGE_SECONDS) return false;
  const expected = createHmac("sha256", SECRET).update(`${time}.`).update(rawBody).digest();
  return timingSafeEqual(expected, Buffer.from(signature, "hex"));
}

if (!SECRET) throw new Error("Set WEBHOOK_SECRET");

createServer(async (request, response) => {
  const chunks: Buffer[] = [];
  for await (const chunk of request) chunks.push(chunk);
  const rawBody = Buffer.concat(chunks);

  if (!isGenuine(String(request.headers["x-signature"] ?? ""), rawBody)) {
    response.writeHead(401).end();
    return;
  }
  const event = JSON.parse(rawBody.toString("utf8"));
  console.log(request.headers["x-webhook-id"], event.type, event.data);
  response.writeHead(204).end();
}).listen(Number(process.env.PORT ?? 4000));
