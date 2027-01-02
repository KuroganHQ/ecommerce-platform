import { flatten } from "@solid-primitives/i18n";
import { describe, expect, it } from "vitest";
import { cs } from "../i18n/cs.ts";
import { en } from "../i18n/en.ts";
import { sk } from "../i18n/sk.ts";
import {
  type Access,
  accountSecurity,
  findPages,
  locate,
  sections,
  settingsOverview,
  visibleSections,
} from "./nav.ts";

const owner: Access = { role: "owner", superadmin: false };
const staff: Access = { role: "staff", superadmin: false };

const outline = (area: "shop" | "settings", access: Access) =>
  Object.fromEntries(visibleSections(area, access).map((s) => [s.id, s.pages.map((p) => p.href)]));

const at = (path: string) => {
  const { area, section, page } = locate(path);
  return [area, section?.id, page?.href];
};

describe("the page a path belongs to", () => {
  it("keeps a detail page under the longest matching entry", () => {
    expect(at("/products/42")).toEqual(["shop", "products", "/products"]);
    expect(at("/marketing/flows/runs/7")).toEqual(["shop", "marketing", "/marketing/flows"]);
    expect(at("/data/imports/3")).toEqual(["settings", "import", "/data/imports"]);
    expect(at("/settings/email-branding")).toEqual([
      "settings",
      "emails",
      "/settings/email-branding",
    ]);
  });

  it("does not match a path that only shares its first letters", () => {
    expect(at("/orders-archive")).toEqual(["shop", undefined, undefined]);
  });

  it("takes the area from the entry, not from the URL prefix", () => {
    for (const path of ["/markets", "/staff", "/feeds", "/imports", "/content/legal"])
      expect(locate(path).area, path).toBe("settings");
    expect(at("/settings/search")).toEqual(["shop", "store", "/settings/search"]);
    expect(at("/settings/recommendations")).toEqual(["shop", "store", "/settings/recommendations"]);
    expect(at("/data/archived-orders")).toEqual(["shop", "orders", "/data/archived-orders"]);
  });

  it("knows the home page and the settings overview", () => {
    expect(at("/")).toEqual(["shop", "home", "/"]);
    expect(at("/settings")).toEqual(["settings", undefined, "/settings"]);
  });

  it("keeps the shop menu beside the page of the account, which no section lists", () => {
    expect(at("/account/security")).toEqual(["shop", undefined, "/account/security"]);
    expect(at("/nowhere")).toEqual(["shop", undefined, undefined]);
  });
});

describe("the menu a role sees", () => {
  it("gives an owner the sections and topics of the spec, in order", () => {
    expect(outline("shop", owner)).toEqual({
      home: ["/"],
      orders: [
        "/orders",
        "/withdrawals",
        "/payments/exceptions",
        "/payments/bank",
        "/data/archived-orders",
      ],
      products: ["/products", "/categories", "/collections", "/inventory", "/parameters"],
      customers: ["/customers", "/marketing/segments", "/marketing/subscribers"],
      marketing: ["/marketing/campaigns", "/marketing/flows", "/marketing/reviews"],
      discounts: ["/sales", "/coupons", "/price-lists"],
      store: [
        "/themes",
        "/themes/look",
        "/themes/code",
        "/home-page",
        "/content/pages",
        "/content/blog",
        "/content/menus",
        "/content/redirects",
        "/settings/search",
        "/settings/recommendations",
        "/settings/shopping-assistants",
      ],
      analytics: ["/analytics", "/insights", "/experiments"],
      apps: ["/apps"],
    });
    expect(Object.entries(outline("settings", owner))).toEqual([
      [
        "shop",
        [
          "/settings/brand",
          "/markets",
          "/settings/domains",
          "/settings/checkout-origins",
          "/settings/customer-sign-in",
          "/content/legal",
          "/billing",
        ],
      ],
      ["payments", ["/settings/payments", "/settings/tax"]],
      ["shipping", ["/settings/shipping", "/settings/modules"]],
      ["emails", ["/settings/emails", "/settings/email-branding", "/settings/staff-emails"]],
      ["team", ["/staff", "/audit-log", "/data/privacy"]],
      [
        "integrations",
        [
          "/feeds",
          "/settings/ad-tracking",
          "/settings/ecomail",
          "/settings/heureka",
          "/settings/webhooks",
          "/settings/developers",
        ],
      ],
      ["import", ["/move", "/imports", "/data/imports"]],
      ["assistant", ["/settings/ai"]],
    ]);
  });

  it("hides the topics a staff member can open nothing in", () => {
    expect(outline("settings", staff)).toEqual({
      shop: [
        "/settings/brand",
        "/markets",
        "/settings/domains",
        "/settings/customer-sign-in",
        "/content/legal",
      ],
      payments: ["/settings/payments", "/settings/tax"],
      shipping: ["/settings/shipping", "/settings/modules"],
      emails: ["/settings/email-branding", "/settings/staff-emails"],
      integrations: ["/feeds", "/settings/ecomail"],
      assistant: ["/settings/ai"],
    });
    expect(outline("shop", staff).analytics).toEqual(["/analytics", "/insights"]);
  });

  it("shows Google searches only where the installation can read them", () => {
    const access: Access = { role: "staff", superadmin: false, searchConsole: true };
    expect(outline("shop", access).analytics).toEqual([
      "/analytics",
      "/insights",
      "/insights/google",
    ]);
    expect(outline("shop", owner).analytics).not.toContain("/insights/google");
  });

  it("opens a section on the first page the role may see", () => {
    const first = (access: Access) =>
      visibleSections("settings", access).find((s) => s.id === "emails")?.pages[0].href;
    expect(first(owner)).toBe("/settings/emails");
    expect(first(staff)).toBe("/settings/email-branding");
  });

  it("shows platform pages to superadmins only, whatever their shop role", () => {
    expect(outline("shop", { role: "staff", superadmin: true }).platform).toEqual([
      "/platform/jobs",
      "/platform/apps",
    ]);
    expect(outline("shop", owner).platform).toBeUndefined();
  });
});

it("keeps every page of the old menu but AI bulk edit, with its role", () => {
  const old = {
    staff: `/ /analytics /insights /insights/google /orders /customers /withdrawals /payments/exceptions /payments/bank /products
      /categories /parameters /inventory /collections /price-lists /sales /coupons
      /marketing/campaigns /marketing/segments /marketing/subscribers /marketing/reviews
      /marketing/flows /content/pages /content/blog /content/menus /content/legal
      /content/redirects /themes /themes/look /home-page /feeds /data/archived-orders /settings/search
      /settings/recommendations /settings/shopping-assistants /settings/customer-sign-in /settings/ai /settings/brand /markets /settings/shipping /settings/modules /settings/payments
      /settings/tax /settings/domains /settings/email-branding /settings/staff-emails /settings/ecomail /platform/jobs /platform/apps /apps`,
    admin: `/themes/code /experiments /move /imports /data/imports /data/privacy /settings/emails
      /staff /audit-log /settings/webhooks /settings/developers /settings/ad-tracking /settings/heureka /settings/checkout-origins`,
    owner: "/billing",
  };
  const pages = sections.flatMap((s) => s.pages);
  for (const [min, hrefs] of Object.entries(old))
    expect(
      pages
        .filter((p) => p.min === min)
        .map((p) => p.href)
        .sort(),
    ).toEqual(hrefs.split(/\s+/).sort());
});

describe("finding a page by typing", () => {
  const found = (q: string, access = owner) => findPages(q, access).map(({ page }) => page.href);

  it("knows the name in Czech, Slovak and English whatever language is on", () => {
    for (const name of ["Odběratelé", "Odberatelia", "Subscribers"])
      expect(found(name), name).toEqual(["/marketing/subscribers"]);
    for (const name of ["Přesměrování", "Presmerovania", "Redirects"])
      expect(found(name), name).toContain("/content/redirects");
  });

  it("finds every page and section by its name in each language", () => {
    const access: Access = { role: "owner", superadmin: true, searchConsole: true };
    const pages = [settingsOverview, accountSecurity, ...sections.flatMap((s) => s.pages)];
    for (const names of [cs, sk, en].map((d) => flatten(d))) {
      for (const page of pages) expect(found(names[page.label], access)).toContain(page.href);
      for (const { label, pages } of sections)
        expect(found(names[label], access)).toEqual(
          expect.arrayContaining(pages.map((p) => p.href)),
        );
    }
  });

  it("finds the pages outside the menu and the AI page by the names the admin shows", () => {
    for (const name of ["Zabezpečení", "Zabezpečenie", "Security"])
      expect(found(name), name).toContain("/account/security");
    expect(found("AI")).toContain("/settings/ai");
  });

  it("ignores case, diacritics and spaces around the text", () => {
    expect(found("dane")).toContain("/settings/tax");
    expect(found("  DANĚ ")).toContain("/settings/tax");
  });

  it("puts a name that starts with the text before one that only contains it", () => {
    const pay = found("pay");
    expect(pay.slice(0, 2)).toEqual(["/payments/exceptions", "/settings/payments"]);
    expect(found("segments")[0]).toBe("/marketing/segments");
    expect(found("mail")).toContain("/settings/emails");
  });

  it("finds the pages of a menu section by its name, after the pages named like it", () => {
    expect(found("Marketing")).toEqual([
      "/marketing/campaigns",
      "/marketing/flows",
      "/marketing/reviews",
    ]);
    expect(found("Import")[0]).toBe("/imports");
  });

  it("offers only pages the person may open", () => {
    expect(found("Webhooks")).toEqual(["/settings/webhooks"]);
    expect(found("Webhooks", staff)).toEqual([]);
    expect(found("Background jobs")).toEqual([]);
    expect(found("Background jobs", { role: "staff", superadmin: true })).toEqual([
      "/platform/jobs",
    ]);
  });

  it("finds the settings overview, and nothing for a blank or unknown text", () => {
    expect(found("All settings")).toEqual(["/settings"]);
    expect(found(" ")).toEqual([]);
    expect(found("qwertz")).toEqual([]);
  });
});
