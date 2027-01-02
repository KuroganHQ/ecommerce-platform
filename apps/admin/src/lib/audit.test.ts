import { flatten } from "@solid-primitives/i18n";
import { describe, expect, it, vi } from "vitest";
import openapi from "../../../../openapi.json?raw";
import { cs } from "../i18n/cs.ts";
import { en } from "../i18n/en.ts";
import { sk } from "../i18n/sk.ts";
import type { Schemas } from "./api.ts";
import { actorName, peopleOptions, sentence } from "./audit.ts";

vi.hoisted(() =>
  Object.assign(globalThis, {
    document: { documentElement: {} },
    localStorage: { getItem: (key: string) => (key === "admin.locale" ? "en" : null) },
  }),
);

type Entry = Schemas["AuditEntry"];

const actions: string[] = JSON.parse(openapi).components.schemas.AuditEntry.properties.action.enum;

const entry = (over: Partial<Entry>): Entry => ({
  id: "018f0000-0000-7000-8000-000000000001",
  actor: "u1",
  actor_email: "anna@example.test",
  actor_key: null,
  action: "product.updated",
  entity: "product",
  entity_id: "018f0000-0000-7000-8000-0000000000aa",
  record: null,
  diff: {},
  at: "2026-12-23T10:00:00Z",
  ...over,
});

describe("activity log", () => {
  it("has a sentence for every action the server can write, in every language", () => {
    expect(actions.length).toBeGreaterThan(100);
    for (const dictionary of [en, cs, sk]) {
      const texts: Record<string, unknown> = flatten(dictionary);
      expect(actions.filter((action) => !texts[`audit.did.${action}`])).toEqual([]);
    }
  });

  it("names the record and links to it", () => {
    expect(sentence(entry({ record: { label: "Yoga bag", product_id: "p1" } }))).toEqual({
      did: "Changed product",
      record: "Yoga bag",
      href: "/products/018f0000-0000-7000-8000-0000000000aa",
      detail: undefined,
    });
    expect(
      sentence(
        entry({
          action: "inventory.adjusted",
          entity: "variant",
          record: { label: "Yoga bag · YB-1", product_id: "p1" },
          diff: { delta: -3, before: { on_hand: 10 }, after: { on_hand: 7 } },
        }),
      ),
    ).toEqual({
      did: "Changed the stock of",
      record: "Yoga bag · YB-1",
      href: "/products/p1",
      detail: "10 → 7",
    });
  });

  it("calls PayU, TatraPay, PayPal and GoPay payment providers and a carrier a carrier", () => {
    const connected = (entity_id: string) =>
      sentence(entry({ action: "carrier_account.updated", entity: "carrier_account", entity_id }));
    expect(connected("payu")).toMatchObject({
      did: "Changed the connection to payment provider",
      record: "PayU",
      href: "/settings/modules",
    });
    expect(connected("tatrapay")).toMatchObject({
      did: "Changed the connection to payment provider",
      record: "TatraPay",
    });
    expect(connected("paypal")).toMatchObject({
      did: "Changed the connection to payment provider",
      record: "PayPal",
    });
    expect(connected("gopay")).toMatchObject({
      did: "Changed the connection to payment provider",
      record: "GoPay",
    });
    expect(connected("ppl")).toMatchObject({
      did: "Changed the connection to carrier",
      record: "PPL",
    });
  });

  it("takes the name from the change when the record is gone, and does not link to it", () => {
    expect(
      sentence(
        entry({
          action: "product.deleted",
          diff: {
            before: {
              translations: [
                { locale: "cs", name: "Taška" },
                { locale: "en", name: "Bag" },
              ],
            },
          },
        }),
      ),
    ).toMatchObject({ did: "Deleted product", record: "Bag", href: undefined });
    expect(
      sentence(
        entry({ action: "coupon.deleted", entity: "coupon", diff: { before: { code: "LETO15" } } }),
      ),
    ).toMatchObject({ did: "Deleted coupon", record: "LETO15", href: undefined });
    expect(sentence(entry({ action: "campaign.cancel", entity: "campaign" }))).toMatchObject({
      did: "Stopped campaign",
      record: "(deleted since)",
      href: undefined,
    });
  });

  it("says what changed in words, never in codes", () => {
    expect(
      sentence(
        entry({
          action: "staff.role_changed",
          entity: "staff_member",
          record: { label: "petr@example.test", product_id: null },
          diff: { from: "staff", to: "admin" },
        }),
      ),
    ).toMatchObject({ record: "petr@example.test", detail: "Staff → Admin", href: "/staff" });
    expect(
      sentence(
        entry({ action: "order.exported", entity: "order", entity_id: null, diff: { rows: 128 } }),
      ),
    ).toEqual({
      did: "Downloaded orders",
      record: undefined,
      href: undefined,
      detail: "128 orders",
    });
    expect(
      sentence(
        entry({
          action: "invoice.exported",
          entity: "invoice",
          entity_id: null,
          diff: { rows: 2, from: "2026-09-01", to: "2026-09-30" },
        }),
      ),
    ).toMatchObject({ did: "Downloaded documents for POHODA", detail: "2 documents" });
    expect(
      sentence(
        entry({
          action: "product.exported",
          entity: "product",
          entity_id: null,
          diff: { rows: 5 },
        }),
      ),
    ).toEqual({
      did: "Downloaded a table of products",
      record: undefined,
      href: undefined,
      detail: "5 products",
    });
    expect(
      sentence(
        entry({
          action: "inventory.exported",
          entity: "variant",
          entity_id: null,
          diff: { rows: 6 },
        }),
      ),
    ).toEqual({
      did: "Downloaded a table of stock",
      record: undefined,
      href: undefined,
      detail: "6 variants",
    });
    expect(
      sentence(
        entry({
          action: "payment_method.configured",
          entity: "payment_method",
          entity_id: "m:cod",
          diff: { kind: "cod", input: { enabled: false } },
        }),
      ),
    ).toMatchObject({ record: "Cash on delivery", detail: "Off", href: "/settings/payments" });
    expect(
      sentence(
        entry({
          action: "email_text.update",
          entity: "email_template_text",
          entity_id: "order_confirmation:sk",
        }),
      ),
    ).toMatchObject({ record: "Order confirmation (Slovak)" });
  });

  it("shows a neutral sentence for an action it does not know", () => {
    const unknown = entry({ entity: "thing", entity_id: "x" });
    Object.assign(unknown, { action: "thing.happened" });
    expect(sentence(unknown)).toEqual({
      did: "Made a change",
      record: undefined,
      href: undefined,
      detail: undefined,
    });
  });

  it("names who did it", () => {
    expect(actorName(entry({}), "u1")).toBe("You");
    expect(actorName(entry({}), "u2")).toBe("anna@example.test");
    expect(actorName(entry({ actor: "platform", actor_email: null }), "u2")).toBe(
      "Platform operator",
    );
    expect(
      actorName(entry({ actor: "key:1", actor_email: null, actor_key: "Warehouse" }), "u2"),
    ).toBe("Warehouse (API key)");
    expect(actorName(entry({ actor: "payu", actor_email: null }), "u2")).toBe("PayU");
    expect(actorName(entry({ actor: "move:1", actor_email: null }), "u2")).toBe(
      "Automatic",
    );
    expect(actorName(entry({ actor: "system:sweeper", actor_email: null }), "u2")).toBe(
      "Automatic",
    );
    expect(actorName(entry({ actor: "xYz", actor_email: null }), "u2")).toBe(
      "A former team member",
    );
  });

  it("offers everyone who has entries, also people who left, and no automatic work", () => {
    const at = "2026-12-03T10:00:00Z";
    const person = (actor: string, actor_email: string | null) => ({
      actor,
      actor_email,
      last_at: at,
    });
    const people = [
      person("u1", "me@example.test"),
      person("u2", "anna@example.test"),
      person("gone", null),
      person("platform", null),
      person("system:sweeper", null),
      person("seed", null),
    ];
    expect(peopleOptions(people, "u1")).toEqual([
      { value: "u1", label: "me@example.test (you)" },
      { value: "u2", label: "anna@example.test" },
      { value: "gone", label: expect.stringMatching(/^A former team member \(last entry .*2026/) },
      { value: "platform", label: "Platform operator" },
    ]);
  });

  it("names blog posts and pages, links to them, and says what a campaign's date means", () => {
    expect(
      sentence(
        entry({
          action: "page.updated",
          entity: "page",
          entity_id: "g1",
          record: { label: "Care" },
        }),
      ),
    ).toMatchObject({ did: "Changed page", record: "Care", href: "/content/pages/g1" });
    const post = { label: "How to choose", page_kind: "blog_post" as const };
    expect(
      sentence(entry({ action: "page.updated", entity: "page", entity_id: "g2", record: post })),
    ).toMatchObject({
      did: "Changed article",
      record: "How to choose",
      href: "/content/blog/g2",
    });
    expect(
      sentence(
        entry({
          action: "page.deleted",
          entity: "page",
          entity_id: "g3",
          diff: { before: { kind: "blog_post", translations: [{ locale: "en", title: "Old" }] } },
        }),
      ),
    ).toMatchObject({ did: "Deleted article", record: "Old", href: undefined });
    expect(
      sentence(
        entry({
          action: "campaign.schedule",
          entity: "campaign",
          record: { label: "Winter" },
          diff: { scheduled_at: "2026-12-24T10:00:00Z" },
        }),
      ).detail,
    ).toMatch(/^scheduled for .*2026/);
  });
});
