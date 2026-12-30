import { createHmac, timingSafeEqual } from "node:crypto";
import { createServer } from "node:http";

const { API_URL, CLIENT_ID, CLIENT_SECRET, SIGNING_SECRET, PORT = "8070" } = process.env;

/** Shop id -> { name, key, notes }. A real app keeps this in a database and the key encrypted. */
const shops = new Map();
/** Ids of webhooks that were handled: the platform sends one again when it got no answer. */
const handled = new Set();

/** `X-Signature: t=<unix seconds>,v1=<hex HMAC-SHA256(secret, "<t>.<raw body>")>` */
export function isSigned(header, body, secret, now = Date.now() / 1000) {
  const [, time, hex] = /^t=(\d+),v1=([0-9a-f]{64})$/.exec(header ?? "") ?? [];
  if (!time || Math.abs(now - Number(time)) > 300) return false;
  const expected = createHmac("sha256", secret).update(`${time}.`).update(body).digest();
  return timingSafeEqual(expected, Buffer.from(hex, "hex"));
}

/** The shop owner agreed and the browser is here with a code: swap it for the shop's API key. */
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
  if (!answer.ok) return undefined;
  const { access_token: key, shop_id: id, shop_name: name } = await answer.json();
  shops.set(id, { name, key, notes: shops.get(id)?.notes ?? [] });
  console.log(`installed in ${name}`);
  return name;
}

async function onEvent({ type, shop_id: id, data }) {
  const shop = shops.get(id);
  if (!shop) return;
  if (type === "app.uninstalled") {
    shops.delete(id);
    console.log(`uninstalled from ${shop.name}`);
    return;
  }
  if (type !== "order.created") return;
  const answer = await fetch(`${API_URL}/admin/v1/orders/${data.order_id}`, {
    headers: { authorization: `Bearer ${shop.key}` },
  });
  if (!answer.ok) throw new Error(`the order was not read: ${answer.status}`);
  const { order } = await answer.json();
  const total = `${order.total.amount_minor / 100} ${order.total.currency}`;
  const note = `order ${order.number} for ${total}`;
  shop.notes.push(note);
  console.log(`${shop.name}: ${note}`);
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

async function answer(request) {
  const url = new URL(request.url, "http://app");
  if (request.method === "GET" && url.pathname === "/install") {
    const shop = await install(url.searchParams.get("code") ?? "");
    return shop
      ? [
          200,
          page(
            "Order notes is connected",
            `It now writes down every new order of ${shop}. You can close this page.`,
          ),
        ]
      : [
          400,
          page(
            "Order notes is not connected",
            "The link has expired or was used already. Go back to your shop and connect the app again.",
          ),
        ];
  }
  if (request.method === "POST" && url.pathname === "/webhooks") {
    const body = await read(request);
    if (!isSigned(request.headers["x-signature"], body, SIGNING_SECRET)) return [401, ""];
    const id = request.headers["x-webhook-id"];
    if (!handled.has(id)) {
      await onEvent(JSON.parse(body));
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
