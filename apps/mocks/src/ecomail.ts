import type { Context, Hono } from "hono";

/**
 * Ecomail API v2 stand-in, shapes from https://docs.ecomail.cz/openapi.json (2026-12-28) and the
 * status webhook from https://support.ecomail.cz/cs/articles/2241902. Nothing was compared with
 * Ecomail itself. Every key is an account of its own; one that starts with "refused" or was revoked
 * is not accepted. `/ecomail/test/*` plays the people and the troubles of the real service.
 */
const LISTS = [
  { id: 1, name: "Newsletter" },
  { id: 2, name: "VIP" },
];
const CODES = { subscribed: 1, unsubscribed: 2, bounced: 4, complained: 5, not_confirmed: 6 };
const DOES = { subscribes: 1, leaves: 2, bounces: 4, complains: 5 } as const;
const MAX_ACCOUNTS = 1_000;
const MAX_CONTACTS = 10_000;

interface Contact {
  email: string;
  status: number;
  subscribed_at: string | null;
  unsubscribed_at: string | null;
  custom_fields: Record<string, unknown>;
}
interface Account {
  contacts: Map<string, Contact>;
  webhooks: Map<number, string>;
  trouble: string | null;
}
const accounts = new Map<string, Account>();
const revoked = new Set<unknown>();

const now = () => new Date().toISOString().replace("Z", "000Z");
const at = (list: number, email: string) => `${list} ${email.toLowerCase()}`;
const wrong = (c: Context, status: 401 | 404 | 422 | 502 | 507, message: string) =>
  c.json({ errors: [message] }, status);

function accountOf(key: unknown): Account | null {
  if (typeof key !== "string" || !key || key.startsWith("refused")) return null;
  const known = accounts.get(key);
  if (known) return known;
  if (accounts.size >= MAX_ACCOUNTS) return null;
  const account: Account = { contacts: new Map(), webhooks: new Map(), trouble: null };
  accounts.set(key, account);
  return account;
}

type Act = (account: Account, list: number) => Response | Promise<Response>;

async function answer(c: Context, act: Act): Promise<Response> {
  const key = c.req.header("key");
  const account = revoked.has(key) ? null : accountOf(key);
  if (!account) return wrong(c, 401, "Wrong api key");
  const { trouble } = account;
  account.trouble = null;
  if (trouble === "busy")
    return c.json({ message: "Too Many Attempts." }, 429, { "retry-after": "30" });
  if (trouble === "down") return wrong(c, 502, "Bad gateway");
  const list = c.req.param("list");
  if (list && !LISTS.some((l) => String(l.id) === list)) return wrong(c, 404, "List not found");
  const done = await act(account, Number(list));
  return trouble === "loses_answer" ? wrong(c, 502, "Bad gateway") : done;
}

const row = (list: number, contact: Contact) => ({ list_id: list, ...contact, source: "api" });

const withoutDate = (list: number, contact: Contact) => {
  const { unsubscribed_at: _, ...shown } = row(list, contact);
  return shown;
};

export function ecomailRoutes(app: Hono) {
  app.get("/ecomail/lists", (c) => answer(c, () => c.json(LISTS)));

  app.get("/ecomail/lists/:list/subscribers", (c) =>
    answer(c, (account, list) => {
      const status = CODES[(c.req.query("status") ?? "subscribed") as keyof typeof CODES];
      const page = Math.max(1, Number(c.req.query("page") ?? 1));
      const size = Math.min(5000, Math.max(1, Number(c.req.query("per_page") ?? 20)));
      const found = [...account.contacts]
        .filter(([key, contact]) => key.startsWith(`${list} `) && contact.status === status)
        .map(([, contact]) => row(list, contact));
      return c.json({
        current_page: page,
        data: found.slice((page - 1) * size, page * size),
        per_page: size,
        total: found.length,
      });
    }),
  );

  app.get("/ecomail/lists/:list/subscriber/:email", (c) =>
    answer(c, (account, list) => {
      const contact = account.contacts.get(at(list, c.req.param("email")));
      return contact
        ? c.json({ subscriber: withoutDate(list, contact) })
        : wrong(c, 404, "Subscriber was not found in the list");
    }),
  );

  app.post("/ecomail/search", (c) =>
    answer(c, async (account) => {
      const asked = await c.req.json().catch(() => null);
      const email = String(asked?.query);
      const found = LISTS.flatMap(({ id }) => {
        const contact = account.contacts.get(at(id, email));
        return contact ? [row(id, contact)] : [];
      });
      return c.json(found);
    }),
  );

  app.post("/ecomail/lists/:list/subscribe", (c) =>
    answer(c, async (account, list) => {
      const asked = await c.req.json().catch(() => null);
      const email = asked?.subscriber_data?.email;
      if (typeof email !== "string" || !/^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(email))
        return wrong(c, 422, "Invalid email address");
      if (account.contacts.size >= MAX_CONTACTS) return wrong(c, 507, "Full");
      const custom_fields = asked.subscriber_data.custom_fields ?? {};
      const known = account.contacts.get(at(list, email));
      if (!known) {
        const status = asked.skip_confirmation === true ? 1 : 6;
        const contact = {
          email,
          status,
          subscribed_at: now(),
          unsubscribed_at: null,
          custom_fields,
        };
        account.contacts.set(at(list, email), contact);
        return c.json({ id: account.contacts.size, email });
      }
      if (asked.update_existing) known.custom_fields = { ...known.custom_fields, ...custom_fields };
      const back = known.status === 2 && asked.resubscribe === true;
      if (back || (known.status === 6 && asked.skip_confirmation === true)) {
        known.status = 1;
        known.subscribed_at = now();
      }
      return c.json({ id: 1, email, already_subscribed: true });
    }),
  );

  app.delete("/ecomail/lists/:list/unsubscribe", (c) =>
    answer(c, async (account, list) => {
      const asked = await c.req.json().catch(() => null);
      const contact = account.contacts.get(at(list, String(asked?.email)));
      if (!contact) return wrong(c, 404, "Subscriber was not found in the list");
      Object.assign(contact, { status: 2, unsubscribed_at: now() });
      return c.json(row(list, contact));
    }),
  );

  app.delete("/ecomail/subscribers/:email/delete", (c) =>
    answer(c, (account) => {
      for (const { id } of LISTS) account.contacts.delete(at(id, c.req.param("email")));
      return c.json({ deleted: true });
    }),
  );

  app.get("/ecomail/test/contacts", (c) => {
    const account = accountOf(c.req.query("key"));
    return account ? c.json(Object.fromEntries(account.contacts)) : wrong(c, 404, "no account");
  });
  app.put("/ecomail/test/contacts", async (c) => {
    const { key, list, email, does } = await c.req.json();
    const account = accountOf(key);
    const status = DOES[does as keyof typeof DOES];
    if (!account || !status) return wrong(c, 422, "expected { key, list, email, does }");
    const contact = account.contacts.get(at(list, email)) ?? {
      email,
      status,
      subscribed_at: now(),
      unsubscribed_at: null,
      custom_fields: {},
    };
    contact.status = status;
    if (status === 2) contact.unsubscribed_at = now();
    account.contacts.set(at(list, email), contact);
    const url = account.webhooks.get(Number(list));
    if (url && status <= 2) {
      const word = status === 2 ? "UNSUBSCRIBED" : "SUBSCRIBED";
      const payload = { email, status: word, status_code: status, listId: list, campaignId: null };
      await fetch(url, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ payload }),
      });
    }
    return c.json(contact);
  });
  app.put("/ecomail/test/webhook", async (c) => {
    const { key, list, url } = await c.req.json();
    accountOf(key)?.webhooks.set(Number(list), String(url));
    return c.json({ url });
  });
  app.put("/ecomail/test/revoked", async (c) => {
    const { key } = await c.req.json();
    if (accountOf(key)) revoked.add(key);
    return c.json({ key });
  });
  app.put("/ecomail/test/trouble", async (c) => {
    const { key, trouble } = await c.req.json();
    const account = accountOf(key);
    if (account) account.trouble = String(trouble);
    return c.json({ trouble });
  });
}
