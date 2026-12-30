import { expect, type Locator, type Page, type Route, test } from "@playwright/test";

const SHOP = "0193d1f0-0000-7000-8000-000000000001";
const PAGE = "0193d1f0-0000-7000-8000-0000000000a1";
const CZ = "0193d1f0-0000-7000-8000-0000000000c1";
const BEFORE = "2026-12-20T10:00:00Z";
const LATER = "2999-01-01T08:00:00Z";
const TYPES = ["hero", "page_text", "products", "categories", "blog", "for_you", "text_picture"];

type Section = Record<string, unknown> & { id: string; type: string };
type Call = { call: string; body: Record<string, unknown>; named: string | null };
interface LiveState {
  live: string;
  status: "draft" | "published";
  published_at: string | null;
}
interface Server {
  title: string;
  now: LiveState;
  live: Section[];
  draft?: { id: string; sections: Section[]; from: LiveState };
  supported: string[];
  calls: Call[];
  before?: (call: string) => void | Promise<void>;
}
type Start = Partial<Omit<Server, "draft" | "now"> & Omit<LiveState, "live">> & {
  draft?: Section[];
};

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
const server = ({ draft, status = "published", published_at = BEFORE, ...more }: Start = {}) => {
  const now: LiveState = { live: nextId(), status, published_at };
  const s: Server = {
    title: "O nás",
    now,
    live: [text("Dřív")],
    draft: draft && { id: nextId(), sections: draft, from: now },
    supported: TYPES,
    calls: [],
    ...more,
  };
  return s;
};
const current = (s: Server) => ({ ...s.now, draft: s.draft?.id ?? null });
const revision = (s: Server) => (s.draft ? { ...s.draft.from, draft: s.draft.id } : current(s));
const same = (a: object, b: object) =>
  Object.entries(a).every(([key, value]) => value === b[key as keyof typeof b]);
const colleague = {
  writes(s: Server) {
    s.live = [text("Kolegyně")];
    s.now = { ...s.now, live: nextId() };
  },
  publishes(s: Server) {
    s.now = { ...s.now, status: "published", published_at: "2026-12-28T10:00:00Z" };
  },
  takesDown(s: Server) {
    s.now = { ...s.now, status: "draft" };
  },
  moves(s: Server) {
    s.now = { ...s.now, status: "published", published_at: "2997-01-01T08:00:00Z" };
  },
  savesDraft(s: Server) {
    s.draft = { id: nextId(), sections: [text("Její rozepsané")], from: s.now };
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
  const old = { id: nextId(), number: 1, sections: [text("Úplně první")] };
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
      status: s.now.status,
      published_at: s.now.published_at,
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
      case "PATCH /pages/id":
        s.title = body.translations[0].title ?? s.title;
        s.now = { ...s.now, status: body.status ?? s.now.status };
        return json(route, record);
      case "GET /pages/id/sections":
        return json(route, {
          revision: revision(s),
          current: current(s),
          changed_by: null,
          sections: s.live,
          draft: s.draft && {
            id: s.draft.id,
            live_changed: !same(revision(s), current(s)),
            sections: s.draft.sections,
          },
          supported_sections: s.supported,
          components: [],
          missing_translations: [],
          empty_sections: [],
          standard: { title: { cs: s.title }, subtitle: {}, cta: {} },
        });
      case "PUT /pages/id/sections/draft": {
        const { draft, ...from } = body.revision;
        if (draft !== current(s).draft) return refuse(route, "home_draft_changed");
        s.draft = { id: nextId(), sections: body.sections, from };
        return json(route, { id: s.draft.id });
      }
      case "DELETE /pages/id/sections/draft":
        if (named && named !== s.draft?.id) return refuse(route, "home_draft_changed");
        s.draft = undefined;
        return done(route);
      case "POST /pages/id/sections/publish": {
        if (body.revision.draft !== current(s).draft) return refuse(route, "home_draft_changed");
        if (!same(current(s), body.revision)) return refuse(route, "home_live_changed");
        const at = body.when === "now" ? BEFORE : body.when?.from;
        s.live = s.draft?.sections ?? s.live;
        s.now = {
          live: s.draft?.id ?? s.now.live,
          status: "published",
          published_at: at ?? s.now.published_at ?? BEFORE,
        };
        s.draft = undefined;
        return json(route, current(s));
      }
      case "POST /pages/id/sections/take-down":
        s.now = { ...s.now, status: "draft" };
        return json(route, current(s));
      case "GET /pages/id/sections/versions":
        return json(route, {
          items: [
            { id: s.now.live, number: 2, sections: s.live, published_at: BEFORE },
            { ...old, published_at: "2026-11-20T10:00:00Z" },
          ],
        });
      case `POST /pages/id/sections/versions/${old.id}/restore`:
        s.live = old.sections;
        s.now = { ...s.now, live: nextId() };
        return done(route);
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
const CHANGED = "The page in the shop changed in the meantime";
const comesBack = async (page: Page) => {
  const read = page.waitForResponse((r) => r.url().endsWith("/sections"));
  await page.evaluate(() => window.dispatchEvent(new Event("visibilitychange")));
  await read;
};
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
  expect(s.draft?.sections, "her draft is still there").toEqual([text("Její rozepsané")]);
});

const WAYS: [string, Start, (page: Page) => Promise<void>][] = [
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
      if (known) colleague.writes(s);
      await open(page, s);
      await expect(blockText(page)).toHaveValue("Moje");
      if (!known) colleague.writes(s);
      await act(page);
      const question = page.getByRole("dialog");
      await expect(question).toContainText(CHANGED);
      await expect(question).toContainText("It has newer content.");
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

test("an older draft that is saved and opened again still asks", async ({ page }) => {
  const s = server({ draft: [text("Moje")] });
  colleague.writes(s);
  await open(page, s);
  await expect(page.getByText(CHANGED)).toBeVisible();
  await blockText(page).fill("Moje, znovu");
  await saved(page);
  await page.reload();
  await expect(blockText(page)).toHaveValue("Moje, znovu");
  await expect(page.getByText(CHANGED)).toBeVisible();
  await button(page, "Publish changes").click();
  await expect(page.getByRole("dialog")).toContainText("It has newer content.");
  expect(s.live).toEqual([text("Kolegyně")]);
});

const ELSEWHERE = [
  ["published at once", "publishes", "It is in the shop now, since", "Publish changes"],
  ["took out", "takesDown", "It was taken out of the shop.", "Publish page"],
  ["moved to another day", "moves", "Shoppers will see it from Jan 1, 2997", "Publish changes"],
] as const;
for (const [what, act, said, label] of ELSEWHERE) {
  test(`a page with a date that a colleague ${what} meanwhile asks before it is published`, async ({
    page,
  }) => {
    const s = server({ published_at: LATER, draft: [text("Moje")] });
    await open(page, s);
    await expect(blockText(page)).toHaveValue("Moje");
    colleague[act](s);
    const theirs = s.now;
    await button(page, "Publish changes").click();
    const question = page.getByRole("dialog");
    await expect(question).toContainText(CHANGED);
    await expect(question).toContainText(said);
    await expect(question).not.toContainText("It has newer content.");
    await question.getByRole("button", { name: "Look first" }).click();
    expect(s.now, "nothing went live").toEqual(theirs);

    await blockText(page).fill("Moje 2");
    await saved(page);
    await page.reload();
    await expect(page.getByText(said)).toBeVisible();
    await button(page, label).click();
    await question.getByRole("button", { name: "Publish anyway" }).click();
    await expect.poll(() => s.live).toEqual([text("Moje 2")]);
    await expect(page.getByText(CHANGED)).toHaveCount(0);
  });

  test(`what is typed into an open page that a colleague ${what} asks too`, async ({ page }) => {
    const s = server({ published_at: LATER });
    await open(page, s);
    await expect(blockText(page)).toHaveValue("Dřív");
    colleague[act](s);
    await blockText(page).fill("Moje");
    await saved(page);
    await expect(page.getByText(said)).toBeVisible();
    await button(page, "Publish changes").click();
    await expect(page.getByRole("dialog")).toContainText(said);
  });
}

test("keeping my text against a colleague's draft does not answer for the day she chose", async ({
  page,
}) => {
  const s = server({ published_at: LATER });
  await open(page, s);
  await expect(blockText(page)).toHaveValue("Dřív");
  colleague.moves(s);
  colleague.savesDraft(s);
  await blockText(page).fill("Moje");
  await expect(page.getByText("Somebody else changed this page")).toBeVisible();
  await button(page, "Keep my changes").click();
  await saved(page);
  await button(page, "Publish changes").click();
  await expect(page.getByRole("dialog")).toContainText("Shoppers will see it from Jan 1, 2997");
  expect(s.live).toEqual([text("Dřív")]);
});

test("a page opened again soon shows the date that its draft records", async ({ page }) => {
  const s = server({ published_at: LATER });
  await open(page, s, "/content/pages");
  const row = page.getByRole("row").filter({ hasText: "O nás" });
  await row.getByRole("link").click();
  await expect(page.getByText(/^for Jan 1, 2999/)).toBeVisible();
  await page.getByRole("link", { name: "Pages" }).last().click();
  await expect(row).toBeVisible();
  colleague.moves(s);
  await row.getByRole("link").click();
  await expect(blockText(page)).toHaveValue("Dřív");
  await expect(page.getByText(/^for Jan 1, 2997/)).toBeVisible();
  await expect(page.getByText(/2999/)).toHaveCount(0);
  await blockText(page).fill("Moje");
  await saved(page);
  await expect(page.getByText(CHANGED), "nothing happened since it was opened").toHaveCount(0);
});

for (const [what, act, said] of ELSEWHERE)
  test(`an open page that a colleague ${what} says so and changes only on demand`, async ({
    page,
  }) => {
    const s = server({ published_at: LATER });
    await open(page, s);
    const drawn = page.getByText(/^for Jan 1, 2999/);
    await expect(drawn).toBeVisible();
    colleague[act](s);
    await comesBack(page);
    await expect(page.getByText(CHANGED)).toBeVisible();
    await expect(page.getByText(said)).toBeVisible();
    await expect(drawn, "what the person looks at stays").toBeVisible();
    await expect(button(page, "Change the date")).toBeVisible();
    await button(page, "Load the saved version").click();
    await expect(page.getByText(CHANGED)).toHaveCount(0);
    await expect(drawn).toHaveCount(0);
  });

test("a date chosen while a colleague moves the page is not sent over hers", async ({ page }) => {
  const s = server({ published_at: LATER });
  await open(page, s);
  await button(page, "Change the date").click();
  await page.getByLabel("Publish on").fill("2998-01-01T08:00");
  colleague.moves(s);
  const hers = s.now;
  await comesBack(page);
  await button(page, "Publish on this date").click();
  const question = page.getByRole("dialog", { name: CHANGED });
  await expect(question).toContainText("Shoppers will see it from Jan 1, 2997");
  expect(s.now, "her day stays until I answer").toEqual(hers);
  await question.getByRole("button", { name: "Publish anyway" }).click();
  await expect.poll(() => s.now.published_at).toContain("2998-01-01");
  await expect(page.getByText(/^for Jan 1, 2998/)).toBeVisible();
  await expect(page.getByText(CHANGED)).toHaveCount(0);
});

const holds = (s: Server, what: string) => {
  let release = () => {};
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  s.before = (call) => (call === what ? held : undefined);
  return release;
};
const typesOn = async (page: Page) => {
  await blockText(page).focus();
  await page.keyboard.type(" a víc");
};

test("nothing typed while the saved version loads is saved over a colleague's draft", async ({
  page,
}) => {
  const s = server({ published_at: LATER });
  await open(page, s);
  await expect(blockText(page)).toHaveValue("Dřív");
  colleague.moves(s);
  await comesBack(page);
  await expect(page.getByText(CHANGED)).toBeVisible();
  colleague.savesDraft(s);
  const release = holds(s, "GET /pages/id/sections");
  const read = page.waitForRequest((r) => r.url().endsWith("/sections"));
  await button(page, "Load the saved version").click();
  await read;
  await typesOn(page);
  release();
  await expect(page.getByTestId("save-state")).toHaveText(
    "Draft saved. Shoppers do not see it yet.",
  );
  await page.waitForTimeout(1200);
  expect(s.draft?.sections, "her draft is still there").toEqual([text("Její rozepsané")]);
  await expect(blockText(page)).toHaveValue("Její rozepsané");
  await typesOn(page);
  await expect(blockText(page), "then it can be edited again").toHaveValue("Její rozepsané a víc");
});

test("nothing can be typed while a colleague's version replaces mine", async ({ page }) => {
  const s = server({ draft: [text("Moje")] });
  await open(page, s);
  await expect(blockText(page)).toHaveValue("Moje");
  colleague.savesDraft(s);
  await comesBack(page);
  await expect(page.getByText("Somebody else changed this page")).toBeVisible();
  const release = holds(s, "PUT /pages/id/sections/draft");
  await blockText(page).fill("Moje 2");
  await expect.poll(() => s.calls.some(({ call }) => call.endsWith("/draft"))).toBe(true);
  await button(page, "Load the saved version").click();
  await typesOn(page);
  await expect(blockText(page)).toHaveValue("Moje 2");
  release();
  await expect(blockText(page)).toHaveValue("Její rozepsané");
  expect(s.draft?.sections).toEqual([text("Její rozepsané")]);
});

test("discarding my draft does not answer for the day a colleague chose", async ({ page }) => {
  const s = server({ published_at: LATER, draft: [text("Moje")] });
  await open(page, s);
  await expect(blockText(page)).toHaveValue("Moje");
  colleague.moves(s);
  await button(page, "Discard draft").click();
  await page.getByRole("dialog").getByRole("button", { name: "Discard draft" }).click();
  await expect(blockText(page)).toHaveValue("Dřív");
  await expect(page.getByText(CHANGED)).toBeVisible();
  await expect(page.getByText(/^for Jan 1, 2999/)).toBeVisible();
});

test("saving the title brings a colleague's date as news, not in silence", async ({ page }) => {
  const s = server({ published_at: LATER });
  await open(page, s);
  await page.locator("summary").filter({ hasText: "Title and address" }).click();
  await page.getByRole("textbox", { name: "Title", exact: true }).fill("Naše dílna");
  colleague.moves(s);
  await button(page, "Save title and address").click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Naše dílna");
  await expect(page.getByText(CHANGED)).toBeVisible();
  await expect(page.getByText(/^for Jan 1, 2999/)).toBeVisible();
});

test("keeping my text after my draft was discarded does not answer for newer content", async ({
  page,
}) => {
  const s = server({ draft: [text("Moje")] });
  colleague.writes(s);
  await open(page, s);
  await expect(page.getByText(CHANGED)).toBeVisible();
  s.draft = undefined;
  await blockText(page).fill("Moje 2");
  await expect(page.getByText("Somebody else changed this page")).toBeVisible();
  await expect.soft(page.getByText("The draft was discarded.", { exact: false })).toBeVisible();
  await button(page, "Keep my changes").click();
  await saved(page);
  await expect(page.getByText("It has newer content.")).toBeVisible();
  await page.reload();
  await expect(blockText(page)).toHaveValue("Moje 2");
  await button(page, "Publish changes").click();
  await expect(page.getByRole("dialog")).toContainText("It has newer content.");
  expect(s.live).toEqual([text("Kolegyně")]);
});

test("a first change beside a colleague's newer content is kept and asks", async ({ page }) => {
  const s = server();
  await open(page, s);
  await expect(blockText(page)).toHaveValue("Dřív");
  colleague.writes(s);
  await blockText(page).fill("Moje");
  await saved(page);
  await expect(page.getByText("It has newer content.")).toBeVisible();
  await button(page, "Publish changes").click();
  await expect(page.getByRole("dialog")).toContainText("It has newer content.");
  expect(s.live).toEqual([text("Kolegyně")]);
});

test("who takes a page out of the shop is not asked about it", async ({ page }) => {
  const s = server({ draft: [text("Moje")] });
  await open(page, s);
  await button(page, "Take out of the shop").click();
  await page.getByRole("dialog").getByRole("button", { name: "Take out of the shop" }).click();
  await expect(page.getByText("Draft", { exact: true })).toBeVisible();
  await expect(button(page, "Publish page")).toBeVisible();
  await expect(page.getByText(CHANGED)).toHaveCount(0);
  await button(page, "Publish page").click();
  await expect(page.getByText("Published", { exact: true })).toBeVisible();
  expect(s.live).toEqual([text("Moje")]);
});

test("a title that is still being saved leaves the page where a colleague put it", async ({
  page,
}) => {
  const s = server({ status: "draft", published_at: null });
  await open(page, s);
  await page.locator("summary").filter({ hasText: "Title and address" }).click();
  await page.getByRole("textbox", { name: "Title", exact: true }).fill("Naše dílna");
  let release = () => {};
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  const saving = () => s.calls.filter(({ call }) => / \/pages\/id$/.test(call));
  s.before = (call) => (/^P\w+ \/pages\/id$/.test(call) ? held : undefined);
  await button(page, "Save title and address").click();
  await expect.poll(() => saving().length).toBe(1);
  colleague.publishes(s);
  colleague.writes(s);
  release();
  await expect(page.getByText("Changes saved", { exact: true })).toBeVisible();
  expect(s.now.status, "the page stays in the shop").toBe("published");
  expect(saving()[0]?.body, "only what was changed is sent").toEqual({
    translations: [{ locale: "cs", title: "Naše dílna", slug: "nase-dilna" }],
  });
});

const TWICE: [string, Start, (page: Page) => Promise<Locator>, string, string?][] = [
  ["Publish now", { published_at: LATER }, async (page) => button(page, "Publish now"), "/publish"],
  [
    "Publish changes",
    { draft: [text("Moje")] },
    async (page) => button(page, "Publish changes"),
    "/publish",
  ],
  [
    "Publish on this date",
    { published_at: LATER },
    async (page) => {
      await button(page, "Change the date").click();
      return button(page, "Publish on this date");
    },
    "/publish",
    "Change the date",
  ],
  [
    "Take out of the shop",
    {},
    async (page) => {
      await button(page, "Take out of the shop").click();
      return page.getByRole("dialog").getByRole("button", { name: "Take out of the shop" });
    },
    "",
  ],
  [
    "Put back",
    {},
    async (page) => {
      await page.locator("#home-history summary").click();
      return page.getByRole("button", { name: /^Put back the version from/ });
    },
    "/restore",
  ],
];
for (const [name, state, find, end, opener] of TWICE)
  test(`${name}: a second click while it runs does nothing`, async ({ page }) => {
    const s = server(state);
    await open(page, s);
    await expect(blockText(page)).toBeVisible();
    const control = await find(page);
    await expect(control).toBeEnabled();
    let release = () => {};
    const held = new Promise<void>((resolve) => {
      release = resolve;
    });
    s.before = (call) => (call.startsWith("GET") ? undefined : held);
    const sent = () =>
      s.calls.filter(({ call }) => !call.endsWith("/preview") && call.endsWith(end)).length;
    await control.evaluate((el: HTMLElement) => {
      el.click();
      el.click();
    });
    await expect.poll(sent).toBe(1);
    for (const other of ["Publish now", "Change the date"])
      for (const shown of await button(page, other).all()) await expect(shown).toBeDisabled();
    const running = opener ? button(page, opener) : control;
    await expect(running).toHaveAttribute("aria-busy", "true");
    await running.click({ force: true });
    release();
    await expect(page.locator("[aria-busy=true]")).toHaveCount(0);
    await expect(page.getByTestId("save-state")).not.toContainText("Saving");
    await page.waitForTimeout(300);
    expect(sent()).toBe(1);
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
  s.before = (call) => (/^P\w+ \/pages\/id$/.test(call) ? held : undefined);
  await title.fill("Naše dílna");
  await button(page, "Save title and address").click();
  await expect.poll(() => s.calls.some(({ call }) => / \/pages\/id$/.test(call))).toBe(true);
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
  const sections = s.draft?.sections;
  expect(sections?.map(({ type }) => type)).toEqual(["hero", "text_picture", "page_text"]);
  expect(sections?.at(-1)?.blocks).toEqual({ cs: text("Kdo jsme").blocks?.["cs" as never] });
  await expect(button(page, "Write the text of the page")).toHaveCount(0);
});
