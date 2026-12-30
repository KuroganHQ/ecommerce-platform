import { expect, type Page, type Route, test } from "@playwright/test";

const SHOP = "0193d1f0-0000-7000-8000-000000000001";
const PAGE = "0193d1f0-0000-7000-8000-0000000000a1";
const CZ = "0193d1f0-0000-7000-8000-0000000000c1";
const BEFORE = "2026-12-20T10:00:00Z";
const LATER = "2999-01-01T08:00:00Z";
const TYPES = ["hero", "page_text", "products", "categories", "blog", "for_you", "text_picture"];

type Section = Record<string, unknown> & { id: string; type: string };
type Call = { call: string; body: Record<string, unknown>; named: string | null };
interface Server {
  title: string;
  status: "draft" | "published";
  published_at: string | null;
  live: Section[];
  draft?: Section[];
  revision: { live: string | null; draft: string | null };
  liveChanged: boolean;
  supported: string[];
  calls: Call[];
  before?: (call: string) => void | Promise<void>;
}

const text = (cs: string): Section => ({
  id: "page-text",
  type: "page_text",
  blocks: { cs: [{ type: "heading", text: cs, level: 2 }] },
});
const story: Section = {
  id: "s-story",
  type: "text_picture",
  heading: { cs: "Dílna" },
  text: { cs: "Šijeme." },
};
let count = 0;
const nextId = () => `0193d1f0-0000-7000-8000-${String(++count).padStart(12, "0")}`;
const server = (more: Partial<Server> = {}): Server => ({
  title: "O nás",
  status: "published",
  published_at: BEFORE,
  live: [text("Dřív")],
  revision: { live: nextId(), draft: more.draft ? nextId() : null },
  liveChanged: false,
  supported: TYPES,
  calls: [],
  ...more,
});
const colleague = {
  publishes(s: Server) {
    s.live = [text("Kolegyně")];
    s.revision = { ...s.revision, live: nextId() };
    s.liveChanged = Boolean(s.draft);
  },
  savesDraft(s: Server) {
    s.draft = [text("Její rozepsané")];
    s.revision = { ...s.revision, draft: nextId() };
  },
};

async function open(page: Page, s: Server, at = `/content/pages/${PAGE}`) {
  const headers = {
    "access-control-allow-origin": "*",
    "access-control-allow-headers": "*",
    "access-control-allow-methods": "*",
  };
  const part = (v: object) => Buffer.from(JSON.stringify(v)).toString("base64url");
  const now = Math.floor(Date.now() / 1000);
  const claims = { sub: "owner", email: "owner@lnen.example", exp: now + 3600, iat: now };
  await page.addInitScript(() => localStorage.setItem("admin.locale", "en"));
  await page.route("**/api/auth/token", (route) =>
    route.fulfill({ json: { token: `${part({ alg: "EdDSA" })}.${part(claims)}.x` } }),
  );
  await page.route(/\/\/preview-/, (route) =>
    route.fulfill({ contentType: "text/html", body: "<main><h1>Preview</h1></main>" }),
  );
  const json = (route: Route, body: unknown) => route.fulfill({ headers, json: body });
  const done = (route: Route) => route.fulfill({ headers, status: 204 });
  const refuse = (route: Route, code: string) =>
    route.fulfill({
      headers,
      status: 409,
      contentType: "application/problem+json",
      json: { type: "about:blank", title: "Refused", status: 409, code },
    });
  await page.route(/\/\/api\.[^/]+\//, async (route) => {
    const request = route.request();
    if (request.method() === "OPTIONS") return route.fulfill({ headers });
    const { pathname, searchParams, port, protocol } = new URL(request.url());
    const path = pathname.replace("/admin/v1", "").replace(PAGE, "id");
    const call = `${request.method()} ${path}`;
    const body = request.method() === "GET" ? {} : (request.postDataJSON() ?? {});
    const named = searchParams.get("draft");
    if (request.method() !== "GET") s.calls.push({ call, body, named });
    await s.before?.(call);
    const translation = { locale: "cs", title: s.title, slug: "o-nas", excerpt: "", blocks: [] };
    const record = {
      id: PAGE,
      kind: "page",
      legal_type: null,
      status: s.status,
      published_at: s.published_at,
      image_asset_id: null,
      translations: [translation],
      created_at: BEFORE,
      updated_at: `2026-12-20T10:00:${String(s.calls.length % 60).padStart(2, "0")}Z`,
    };
    switch (call) {
      case "GET /me":
        return json(route, {
          user_id: "owner",
          email: claims.email,
          is_superadmin: false,
          memberships: [{ tenant_id: SHOP, name: "Demo", slug: "demo", role: "owner" }],
        });
      case "GET /markets":
        return json(route, {
          items: [
            { id: CZ, name: "Czechia", is_default: true, default_locale: "cs", locales: ["cs"] },
          ],
        });
      case "GET /pages":
        return json(route, {
          home: { updated_at: null, unpublished_changes: false },
          items: [
            {
              ...record,
              title: { cs: s.title },
              slug: { cs: "o-nas" },
              unpublished_changes: Boolean(s.draft),
            },
          ],
        });
      case "GET /pages/id":
        return json(route, record);
      case "PUT /pages/id":
        s.title = body.translations[0].title;
        s.status = body.status;
        return json(route, record);
      case "GET /pages/id/sections":
        return json(route, {
          revision: s.revision,
          changed_by: null,
          sections: s.live,
          draft: s.draft
            ? { id: s.revision.draft, live_changed: s.liveChanged, sections: s.draft }
            : null,
          supported_sections: s.supported,
          components: [],
          missing_translations: [],
          empty_sections: [],
          standard: { title: { cs: s.title }, subtitle: {}, cta: {} },
        });
      case "PUT /pages/id/sections/draft":
        if (JSON.stringify(body.revision) !== JSON.stringify(s.revision))
          return refuse(route, "home_draft_changed");
        s.draft = body.sections;
        s.revision = { ...s.revision, draft: nextId() };
        s.liveChanged = false;
        return json(route, { id: s.revision.draft });
      case "DELETE /pages/id/sections/draft":
        if (named && named !== s.revision.draft) return refuse(route, "home_draft_changed");
        s.draft = undefined;
        s.revision = { ...s.revision, draft: null };
        return done(route);
      case "POST /pages/id/sections/publish": {
        const seen = body.revision;
        if (seen.draft !== s.revision.draft) return refuse(route, "home_draft_changed");
        if (seen.live !== s.revision.live) return refuse(route, "home_live_changed");
        s.live = s.draft ?? s.live;
        s.revision = { live: s.revision.draft ?? s.revision.live, draft: null };
        s.draft = undefined;
        s.liveChanged = false;
        s.status = "published";
        s.published_at =
          body.when === "now" ? BEFORE : (body.when?.from ?? s.published_at ?? BEFORE);
        return done(route);
      }
      case "POST /pages/id/sections/preview":
        return json(route, {
          url: `${protocol}//preview-1.localhost:${port}/pages/o-nas?preview_token=t`,
          expires_at: LATER,
        });
      default:
        return json(route, { items: [] });
    }
  });
  await page.goto(at);
}

const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });
const saved = (page: Page) =>
  expect(page.getByTestId("save-state")).toHaveText("Draft saved. Shoppers do not see it yet.");
const blockText = (page: Page) => page.getByLabel("Heading text");
const published = (s: Server) => s.calls.filter(({ call }) => call.endsWith("/publish"));
const onDate = async (page: Page, first: string) => {
  await button(page, first).click();
  await page.getByLabel("Publish on").fill("2998-01-01T08:00");
  await button(page, "Publish on this date").click();
};

test("a draft that a colleague has saved meanwhile is not discarded", async ({ page }) => {
  const s = server({ draft: [text("Moje")] });
  await open(page, s);
  s.before = (call) => {
    if (call === "DELETE /pages/id/sections/draft") colleague.savesDraft(s);
  };
  await button(page, "Discard draft").click();
  await page.getByRole("dialog").getByRole("button", { name: "Discard draft" }).click();
  await expect(page.getByText("Somebody else changed this page")).toBeVisible();
  expect(s.draft, "her draft is still there").toEqual([text("Její rozepsané")]);
});

const WAYS: [string, Partial<Server>, (page: Page) => Promise<void>][] = [
  ["publishing", {}, (page) => button(page, "Publish changes").click()],
  [
    "publishing later",
    { status: "draft", published_at: null },
    (page) => onDate(page, "Publish later"),
  ],
  ["another date", { published_at: LATER }, (page) => onDate(page, "Change the date")],
  ["publishing now", { published_at: LATER }, (page) => button(page, "Publish now").click()],
];
for (const [way, state, act] of WAYS)
  for (const known of [true, false])
    test(`${way} asks before it takes back a live text ${known ? "the editor knows is newer" : "that changed since"}`, async ({
      page,
    }) => {
      const s = server({ ...state, draft: [text("Moje")] });
      if (known) colleague.publishes(s);
      await open(page, s);
      await expect(blockText(page)).toHaveValue("Moje");
      if (!known) colleague.publishes(s);
      await act(page);
      const question = page.getByRole("dialog");
      await expect(question).toContainText("The live page was changed after this draft was saved");
      expect(s.live, "nothing is taken back yet").toEqual([text("Kolegyně")]);
      await question.getByRole("button", { name: "Publish anyway" }).click();
      await expect.poll(() => s.live).toEqual([text("Moje")]);
      const last = published(s).at(-1)?.body;
      const dated = way === "publishing later" || way === "another date";
      const when = way === "publishing now" ? "now" : undefined;
      expect(last?.when, "the question keeps the date").toEqual(
        dated ? { from: expect.stringContaining("2998-01-01") } : when,
      );
    });

for (const changed of [true, false])
  test(`a page with a date can be published now, ${changed ? "with" : "without"} changes`, async ({
    page,
  }) => {
    const s = server({ published_at: LATER, ...(changed && { draft: [text("Moje")] }) });
    await open(page, s);
    await expect(page.getByText("Scheduled", { exact: true })).toBeVisible();
    await button(page, "Publish now").click();
    await expect(page.getByText("Published", { exact: true })).toBeVisible();
    await expect(button(page, "Publish now")).toHaveCount(0);
    expect(s.live).toEqual([text(changed ? "Moje" : "Dřív")]);
  });

test("what is typed while the title is being saved stays", async ({ page }) => {
  const s = server();
  await open(page, s);
  await page.locator("summary").filter({ hasText: "Title and address" }).click();
  const title = page.getByRole("textbox", { name: "Title", exact: true });
  let release = () => {};
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  s.before = (call) => (call === "PUT /pages/id" ? held : undefined);
  await title.fill("Naše dílna");
  await button(page, "Save title and address").click();
  await expect.poll(() => s.calls.some(({ call }) => call === "PUT /pages/id")).toBe(true);
  await title.fill("Naše dílna v Brně");
  release();
  await expect(page.getByText("Changes saved", { exact: true })).toBeVisible();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Naše dílna");
  await expect(title).toHaveValue("Naše dílna v Brně");
  s.before = undefined;
  await button(page, "Save title and address").click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Naše dílna v Brně");
});

test("the list says at once that a page has changes to publish", async ({ page }) => {
  const s = server();
  await open(page, s, "/content/pages");
  const row = page.getByRole("row").filter({ hasText: "O nás" });
  await expect(row).toContainText("Published");
  await expect(row).not.toContainText("Changes not published");
  await row.getByRole("link").click();
  await blockText(page).fill("Teď");
  await saved(page);
  await page.getByRole("link", { name: "Pages" }).last().click();
  await expect(row).toContainText("Changes not published", { timeout: 3_000 });
  await row.getByRole("link").click();
  await button(page, "Discard draft").click();
  await page.getByRole("dialog").getByRole("button", { name: "Discard draft" }).click();
  await expect(page.getByText("The draft is discarded.")).toBeVisible();
  await page.getByRole("link", { name: "Pages" }).last().click();
  await expect(row).toContainText("Published");
  await expect(row).not.toContainText("Changes not published", { timeout: 3_000 });
});

test("a theme without sections on pages still lets staff write the text of any page", async ({
  page,
}) => {
  const hero: Section = { id: "hero", type: "hero", title: { cs: "Nabídka" } };
  const s = server({
    status: "draft",
    published_at: null,
    draft: [hero, story],
    supported: ["hero", "text_picture"],
  });
  await open(page, s);
  await expect(page.getByText("On a page it shows only the title and the text.")).toBeVisible();
  await button(page, "Write the text of the page").click();
  await button(page, "Add block").click();
  await page.getByRole("menuitem", { name: "Heading", exact: true }).click();
  await blockText(page).fill("Kdo jsme");
  await saved(page);
  expect(s.draft?.map(({ type }) => type)).toEqual(["hero", "text_picture", "page_text"]);
  expect(s.draft?.at(-1)?.blocks).toEqual({ cs: text("Kdo jsme").blocks?.["cs" as never] });
  await expect(button(page, "Write the text of the page")).toHaveCount(0);
});
