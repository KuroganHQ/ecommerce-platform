import { expect, type Page, test } from "@playwright/test";
import { expectAccessible } from "./support";

const cash = {
  id: "01a2a000-0000-7000-8000-000000000001",
  name: "Cash",
  query: "payment_method=cod&status=confirmed",
};
const twin = { ...cash, id: "01a2a000-0000-7000-8000-000000000002", name: "Twin" };

async function open(page: Page, at: string) {
  const views = [{ ...cash }, { ...twin }];
  const creations: (string | undefined)[] = [];
  const part = (value: unknown) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const now = Math.floor(Date.now() / 1000);
  const claims = { sub: "u1", email: "me@example.test", iat: now, auth_time: now, exp: now + 3000 };
  const token = `${part({ alg: "none" })}.${part(claims)}.x`;
  await page.addInitScript(() => localStorage.setItem("admin.locale", "en"));
  await page.route("**/api/auth/**", (route) =>
    route.fulfill({ json: route.request().url().endsWith("/token") ? { token } : null }),
  );
  await page.route("**/admin/v1/**", (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname.replace(/^.*\/admin\/v1/, "");
    const id = path.split("/")[2];
    const headers = {
      "access-control-allow-origin": new URL(page.url()).origin,
      "access-control-allow-headers":
        "authorization, content-type, x-tenant-id, idempotency-key, x-e2e-rate-key",
      "access-control-allow-methods": "*",
    };
    const send = (json: unknown, status = 200) => route.fulfill({ status, headers, json });
    if (request.method() === "OPTIONS") return route.fulfill({ status: 204, headers });
    if (path === "/me")
      return send({
        user_id: "u1",
        email: "me@example.test",
        is_superadmin: false,
        memberships: [{ tenant_id: "a", slug: "a", name: "Shop A", role: "owner" }],
      });
    if (!path.startsWith("/saved-views")) return send({ items: [], next_cursor: null, total: 0 });
    if (request.method() === "GET") return send({ items: views });
    if (request.method() === "POST") {
      creations.push(request.headers()["idempotency-key"]);
      const made = { ...request.postDataJSON(), id: "01a2a000-0000-7000-8000-000000000003" };
      views.push(made);
      return send(made, 201);
    }
    const view = views.find((v) => v.id === id);
    if (!view) return send({ code: "not_found" }, 404);
    if (request.method() === "DELETE") {
      views.splice(views.indexOf(view), 1);
      return route.fulfill({ status: 204, headers });
    }
    Object.assign(view, request.postDataJSON());
    return send(view);
  });
  await page.goto(at);
  await expect(tab(page, "Twin")).toBeVisible();
  return { views, creations };
}

const tab = (page: Page, name: string) => page.getByRole("tab", { name, exact: true });
const chosen = (page: Page) =>
  page.getByRole("tablist", { name: "Show" }).locator("[data-selected]");
const edit = async (page: Page, item: string) => {
  await page.getByRole("button", { name: "Edit view" }).click();
  await page.getByRole("menuitem", { name: item }).click();
};

for (const [where, name] of [
  ["an open view", "Twin"],
  ["a fixed tab", "To ship"],
  ["a fixed tab whose filters become those of a view", "All"],
] as const)
  test(`several filters are chosen in one go in ${where}`, async ({ page }) => {
    await open(page, "/orders");
    await tab(page, name).click();
    await page.getByRole("button", { name: "Add filter" }).click();
    const panel = page.getByRole("dialog", { name: "Filter orders" });
    for (const [field, option] of [
      ["Payment method", name === "Twin" ? "Bank transfer" : "Cash on delivery"],
      ["Order status", name === "Twin" ? "Shipped" : "Confirmed"],
      ["Order status", "Delivered"],
    ] as const) {
      await panel.getByRole("tab", { name: field }).click();
      const box = panel.getByRole("checkbox", { name: option, exact: true });
      await box.focus();
      await page.keyboard.press("Space");
      await expect(page).toHaveURL(/(status|payment_method)=/);
      await expect(box).toBeChecked();
      await expect(box).toBeFocused();
    }
    await expect(page).toHaveURL(/status=delivered/);
    await expect(chosen(page)).toHaveText(name === "Twin" ? "All" : name);
  });

test("two views with the same filters are managed on their own", async ({ page }) => {
  const server = await open(page, "/orders");
  await tab(page, "Cash").click();
  await expect(chosen(page)).toHaveText("Cash");
  await tab(page, "Twin").click();
  await expect(chosen(page)).toHaveText("Twin");
  const panel = page.getByRole("tabpanel", { name: "Twin" });
  await expect(tab(page, "Twin")).toHaveAttribute(
    "aria-controls",
    (await panel.getAttribute("id")) ?? "",
  );
  await expectAccessible(page, "an open view");
  await edit(page, "Rename view");
  await page.goBack();
  await expect(page.getByLabel("Name of the view")).toHaveValue("Twin");
  await page.getByLabel("Name of the view").fill("Second");
  await page.keyboard.press("Enter");
  await expect(tab(page, "Second")).toBeVisible();
  expect(server.views.map((v) => v.name)).toEqual(["Cash", "Second"]);
  await tab(page, "Second").click();
  await edit(page, "Delete view");
  await page.getByRole("dialog").getByRole("button", { name: "Delete view" }).click();
  await expect(tab(page, "Second")).toHaveCount(0);
  expect(server.views.map((v) => v.name)).toEqual(["Cash"]);
  await expect(chosen(page)).toHaveText("All");
  await expect(chosen(page)).toBeFocused();
});

test("an address with filters works without the view, and is saved as a new one", async ({
  page,
}) => {
  const server = await open(
    page,
    `/orders?${cash.query}&view=01a2a000-0000-7000-8000-00000000000f`,
  );
  await expect(chosen(page)).toHaveText("All");
  await page.getByRole("button", { name: "Save view" }).click();
  await page.getByLabel("Name of the view").fill("Third");
  await page.keyboard.press("Enter");
  await expect(chosen(page)).toHaveText("Third");
  await expect(tab(page, "Third")).toBeFocused();
  await expect(page).toHaveURL(/status=confirmed/);
  expect(server.creations).toEqual([expect.stringMatching(/.{16,}/)]);
  await tab(page, "All").click();
  await expect(chosen(page)).toHaveText("All");
  await expect(page).toHaveURL("/orders");
});
