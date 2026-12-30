import { createHmac, timingSafeEqual } from "node:crypto";
import { existsSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import path from "node:path";

const { API_URL, CLIENT_ID, CLIENT_SECRET, SIGNING_SECRET, PORT = "8070" } = process.env;
const { SHOPS_FILE = path.join(import.meta.dirname, "shops.json") } = process.env;

const shops = new Map(existsSync(SHOPS_FILE) ? JSON.parse(readFileSync(SHOPS_FILE, "utf8")) : []);
const handled = new Set();

function save() {
  writeFileSync(`${SHOPS_FILE}.new`, JSON.stringify([...shops]), { mode: 0o600 });
  renameSync(`${SHOPS_FILE}.new`, SHOPS_FILE);
}

/** `X-Signature: t=<unix seconds>,v1=<hex HMAC-SHA256(secret, "<t>.<raw body>")>` */
export function isSigned(header, body, secret, now = Date.now() / 1000) {
  const [, time, hex] = /^t=(\d+),v1=([0-9a-f]{64})$/.exec(header ?? "") ?? [];
  if (!time || Math.abs(now - Number(time)) > 300) return false;
  const expected = createHmac("sha256", secret).update(`${time}.`).update(body).digest();
  return timingSafeEqual(expected, Buffer.from(hex, "hex"));
}

async function install(code) {
  const answer = await fetch(`${API_URL}/oauth/token`, {
    method: "POST",
    body: new URLSearchParams({
      grant_type: "authorization_code",
      client_id: CLIENT_ID,
      client_secret: CLIENT_SECRET,
      code,
    }),
  });
  const token = await answer.json();
  if (!answer.ok) {
    console.error(`the platform refused the exchange of a code: ${token.code}`);
    return { refused: token.code };
  }
  const { shop_name: name, access_token: key, installation_id: installation } = token;
  shops.set(token.shop_id, { name, key, installation });
  save();
  console.log(`installed in ${name}`);
  return { name };
}

async function onEvent({ type, shop_id: id, installation_id: installation, data }) {
  const shop = shops.get(id);
  const connected = shop?.installation === installation;
  if (type === "app.uninstalled") {
    if (!connected) return true;
    shops.delete(id);
    save();
    console.log(`uninstalled from ${shop.name}`);
    return true;
  }
  if (!connected) return false;
  if (type !== "order.created") return true;
  const answer = await fetch(`${API_URL}/admin/v1/orders/${data.order_id}`, {
    headers: { authorization: `Bearer ${shop.key}` },
  });
  if (!answer.ok) throw new Error(`the order was not read: ${answer.status}`);
  const { order } = await answer.json();
  const total = `${order.total.amount_minor / 100} ${order.total.currency}`;
  console.log(`${shop.name}: order ${order.number} for ${total}`);
  return true;
}

async function read(request) {
  const parts = [];
  let size = 0;
  for await (const part of request) {
    size += part.length;
    if (size > 1_000_000) throw new Error("the body is too large");
    parts.push(part);
  }
  return Buffer.concat(parts);
}

const asText = (text) => text.replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);
const page = (title, text) =>
  `<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width">
<title>${asText(title)}</title><style>body{font:17px/1.5 system-ui;max-width:34rem;margin:15vh auto;padding:0 1rem}</style>
<h1>${asText(title)}</h1><p>${asText(text)}</p>`;

const REFUSED = {
  invalid_grant: [
    400,
    "The link has expired or was used already. Go back to your shop and connect the app again.",
  ],
  invalid_client: [
    500,
    "The problem is not in your shop: the app is not set up correctly. Its maker has to repair it.",
  ],
};

async function answer(request) {
  const url = new URL(request.url, "http://app");
  if (request.method === "GET" && url.pathname === "/install") {
    const { name, refused } = await install(url.searchParams.get("code") ?? "");
    if (name)
      return [
        200,
        page(
          "Order notes is connected",
          `It now writes down every new order of ${name}. You can close this page.`,
        ),
      ];
    const [status, why] = REFUSED[refused] ?? [502, "Something went wrong. Try again later."];
    return [status, page("Order notes is not connected", why)];
  }
  if (request.method === "POST" && url.pathname === "/webhooks") {
    const body = await read(request);
    if (!isSigned(request.headers["x-signature"], body, SIGNING_SECRET)) return [401, ""];
    const id = request.headers["x-webhook-id"];
    if (!handled.has(id)) {
      if (!(await onEvent(JSON.parse(body)))) return [503, ""];
      handled.add(id);
    }
    return [204, ""];
  }
  return [404, page("Order notes", "There is nothing at this address.")];
}

if (import.meta.main) {
  for (const [name, value] of Object.entries({ API_URL, CLIENT_ID, CLIENT_SECRET, SIGNING_SECRET }))
    if (!value) throw new Error(`${name} is not set`);
  createServer(async (request, response) => {
    const [status, body] = await answer(request).catch((error) => {
      console.error(error.message);
      return [500, ""];
    });
    response.writeHead(status, { "content-type": "text/html; charset=utf-8" }).end(body);
  }).listen(Number(PORT), () => console.log(`listening on ${PORT}`));
}
