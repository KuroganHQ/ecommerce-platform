import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { parseComponent } from "../../../packages/theme-kit/src/components.ts";
import { events, limits, personalData, sharedErrors, source } from "../scripts/facts.ts";
import { llms, pages } from "../scripts/pages.ts";
import {
  bodyOf,
  command,
  referencePages,
  routes,
  type Schema,
  sampleAnswer,
  scopes,
} from "../scripts/reference.ts";
import { answers, bodies, changedFiles, order } from "../scripts/sample-bodies.ts";

const all = pages();
const page = (id: string) => all.find((p) => p.id === id)?.markdown ?? "";
const anchor = (heading: string) =>
  heading
    .toLowerCase()
    .replace(/[^\p{L}\p{N} _-]/gu, "")
    .replaceAll(" ", "-");

describe("the pages", () => {
  it("link only to pages and headings that exist", () => {
    const missing = all.flatMap(({ id, markdown }) =>
      [...markdown.matchAll(/\]\((\/[^)]*)\)/g)].flatMap(([, link = ""]) => {
        if (link === "/llms.txt") return [];
        const [to = "", hash] = link.split("#");
        const target = all.find((p) => (p.id === "index" ? "/" : `/${p.id}/`) === to);
        const headings = [...(target?.markdown.matchAll(/^#{2,3} (.+)$/gm) ?? [])];
        const found = target && (!hash || headings.some(([, h = ""]) => anchor(h) === hash));
        return found ? [] : [`${id}: ${link}`];
      }),
    );
    expect(missing).toEqual([]);
  });

  it("name every scope, event and shared error of the platform", () => {
    for (const scope of scopes) expect(page("api/keys")).toContain(`\`${scope}\``);
    for (const event of events()) expect(page("webhooks/events")).toContain(`| \`${event}\` |`);
    expect(sharedErrors().get("missing_scope")).toEqual([403]);
    expect(page("api/errors")).toContain("| 429 | `rate_limited` |");
    expect(page("api/errors")).toContain("| 400 or 422 | `invalid_query` |");
    expect(page("api/requests")).toContain(`${limits["keys.perSecond"]} a second`);
  });

  it("name the size limit of every kind of request and how long a repeat is remembered", () => {
    for (const larger of ["upload", "{id}/code", "{id}/code/check"])
      expect(page("api/requests")).toContain(
        `| \`POST /admin/v1/themes/revisions/${larger}\` | 20 MB |`,
      );
    expect(page("api/requests")).toContain("| any other request | 1 MB |");
    expect(page("api/requests")).toContain("at least 24 hours");
    expect(page("api/requests")).not.toMatch(/\| a picture/);
    expect(page("api/requests")).toContain("`422 file_too_large`");
  });

  it("tell what personal data a webhook carries and what the code exchange refuses", () => {
    expect(personalData().length).toBeGreaterThan(0);
    for (const { event, field } of personalData())
      expect(page("webhooks/events")).toContain(`\`${field}\` of \`${event}\``);
    expect(page("apps/install")).toContain("| 400 | `invalid_grant` |");
  });

  it("give the signature that the platform computes in its own test", () => {
    const code = source("crates/commerce/src/webhooks.rs");
    const [, vector = ""] = /v1=([0-9a-f]{64})/.exec(code) ?? [];
    expect(vector).not.toBe("");
    expect(page("webhooks/signature")).toContain(vector);
  });

  it("are all in llms.txt", () => {
    const index = llms(all, "https://developers.example.com");
    for (const { id } of all) expect(index).toContain(`(https://developers.example.com/${id}.md)`);
  });
});

describe("the sample component", () => {
  it("is one the platform takes", () => {
    const file = path.join(import.meta.dirname, "../samples/components/pickup-times.json");
    const { settings } = parseComponent("pickup-times", JSON.parse(readFileSync(file, "utf8")));
    expect(settings.map((s) => s.id)).toEqual(["heading", "days"]);
  });

  it("has a name that is free in a theme with the ready-made ones", () => {
    const names = (folder: string) =>
      readdirSync(path.join(import.meta.dirname, folder)).filter((f) => f.endsWith(".json"));
    const taken = names("../../../themes/conversion/src/sections/custom");
    expect(taken).toContain("banner.json");
    expect(names("../samples/components").filter((name) => taken.includes(name))).toEqual([]);
  });
});

describe("the chapters on themes", () => {
  it("name every rule that Check can report, also those of the builder", () => {
    for (const rule of ["foreign-fetch", "set-html", "required-section", "content-config"])
      expect(page("themes/checks")).toContain(`| \`${rule}\` |`);
  });

  it("give the types that the theme gets", () => {
    const text = page("themes/components");
    expect(text).toContain("`{ label: string, href: string }`");
    expect(text).toContain("`{ label: string, href: string, image?: Image \\| null }`");
  });

  it("describe a component as the platform reads it", () => {
    const label = { en: "Title" };
    const takes = (setting: object, more: object = {}) => {
      const settings = [{ id: "title", type: "text", label, ...setting }];
      try {
        parseComponent("note", { name: label, category: "text", settings, ...more });
        return true;
      } catch {
        return false;
      }
    };
    expect(takes({})).toBe(true);
    expect(takes({ label: "Title" })).toBe(false);
    expect(takes({}, { description: "A note" })).toBe(false);
    expect(takes({ id: "h1" })).toBe(false);
    expect(takes({ id: "h" })).toBe(true);
    expect(takes({ type: "list" })).toBe(false);
    expect(takes({ type: "list", item: [] })).toBe(false);
    expect(takes({ type: "number", min: 1, max: 5 })).toBe(false);
    expect(takes({ type: "toggle" })).toBe(true);
    const options = [
      { value: "left", label },
      { value: "right", label },
    ];
    expect(takes({ type: "select", options })).toBe(false);
    expect(takes({ type: "select", options, default: "left" })).toBe(true);
    const text = page("themes/components");
    expect(text).toContain("Exactly two characters are refused");
    expect(text).toContain("`item` (1 to 8 settings)");
  });
});

describe("the image", () => {
  it("copies every file of the platform that the docs are made from", () => {
    const read = readFileSync(path.join(import.meta.dirname, "../scripts/facts.ts"), "utf8");
    const dockerfile = readFileSync(path.join(import.meta.dirname, "../Dockerfile"), "utf8");
    const files = [
      ...read.matchAll(/"((?:crates|packages|themes|examples|apps)\/[^"]+|openapi[^"]*)"/g),
    ].map(([, f]) => f);
    expect(files.length).toBeGreaterThan(5);
    for (const file of [...files, "packages/theme-kit/src"]) expect(dockerfile).toContain(file);
  });
});

const { components } = JSON.parse(source("openapi.json")) as {
  components: { schemas: Record<string, Schema> };
};

function schemaProblems(schema: Schema, value: unknown, at: string): string[] {
  if (schema.$ref)
    return schemaProblems(components.schemas[schema.$ref.split("/").at(-1) ?? ""] ?? {}, value, at);
  if (schema.allOf) return schema.allOf.flatMap((s) => schemaProblems(s, value, at));
  if (schema.oneOf) {
    const each = schema.oneOf.map((s) => schemaProblems(s, value, at));
    return each.some((problems) => problems.length === 0) ? [] : (each.at(-1) ?? []);
  }
  if (schema.enum) return schema.enum.includes(value) ? [] : [`${at}: not in the list`];
  if (Array.isArray(value))
    return value.flatMap((item, i) => schemaProblems(schema.items ?? {}, item, `${at}[${i}]`));
  if (typeof value === "object" && value !== null) {
    const known = schema.properties;
    if (!known) return [];
    const own = Object.entries(value).flatMap(([key, inner]) =>
      known[key] ? schemaProblems(known[key], inner, `${at}.${key}`) : [`${at}.${key}: unknown`],
    );
    const missing = (schema.required ?? []).filter((key) => !(key in value));
    return [...own, ...missing.map((key) => `${at}.${key}: missing`)];
  }
  const types = [schema.type ?? []].flat();
  const type = value === null ? "null" : Number.isInteger(value) ? "integer" : typeof value;
  return types.length === 0 || types.includes(type) ? [] : [`${at}: ${type}, not ${types}`];
}

describe("the reference", () => {
  it("has every route a key can reach, and no other", () => {
    const text = referencePages()
      .map((p) => p.markdown)
      .join("\n");
    const shown = [...text.matchAll(/^`([A-Z]+ \/admin\/v1\/\S+)`$/gm)].map(([, r]) => r);
    expect(shown.toSorted()).toEqual(routes.map((r) => `${r.method} ${r.path}`).toSorted());
    expect(shown).not.toContain("POST /admin/v1/api-keys");
  });

  it("sends bodies that fit openapi.json", () => {
    const sent: Record<string, unknown> = {
      ...bodies,
      create_order: { order, total_minor: 1, currency: "CZK" },
      save_theme_code: { files: changedFiles, state: "state", note: "A note about us" },
    };
    const used = routes.filter((r) => bodyOf(r)?.type === "application/json");
    const problems = used.flatMap((r) =>
      schemaProblems(
        bodyOf(r)?.schema ?? {},
        sent[r.operation.operationId],
        r.operation.operationId,
      ),
    );
    expect(problems).toEqual([]);
    const names = used.map((r) => r.operation.operationId);
    expect(Object.keys(sent).filter((name) => !names.includes(name))).toEqual([]);
  });

  it("prints commands without a gap to fill in", () => {
    for (const route of routes) expect(command(route), route.path).not.toContain("…");
  });

  it("sends the same Idempotency-Key when a command runs again", () => {
    for (const route of routes)
      expect(command(route), route.path).not.toMatch(/Idempotency-Key: \$\(/);
  });

  it("prepares a new order once and repeats only the creation", () => {
    const orders = page("reference/orders").split(/^## /m);
    const create = orders.find((section) => section.startsWith("Create order")) ?? "";
    const blocks = [...create.matchAll(/```bash\n(.*?)```/gs)];
    const [prepare = "", send = ""] = blocks.map(([, block]) => block);
    expect(prepare).toContain("ONCE=$(uuidgen)");
    expect(prepare).toContain("/orders/preview");
    expect(prepare).toContain("currency: .checkout.totals.total.currency");
    expect(send).toContain("Idempotency-Key: $ONCE");
    expect(send).not.toContain("/orders/preview");
  });

  it("names the fields of an answer that the request to change it refuses", () => {
    expect(page("reference/categories")).toContain(
      "`created_at`, `id`, `parent_id`, `position`, `updated_at`",
    );
    expect(page("reference/coupons")).toContain("`used_count`");
  });

  it("marks the requests that can be repeated, and no other", () => {
    const marked = referencePages().flatMap(({ markdown }) =>
      markdown
        .split(/^## /m)
        .filter((section) => section.includes("Safe to repeat"))
        .map((section) => /^`([A-Z]+ \S+)`$/m.exec(section)?.[1]),
    );
    const takeIt = routes.filter((r) =>
      r.operation.parameters?.some((p) => p.name === "Idempotency-Key"),
    );
    expect(marked).not.toEqual([]);
    expect(marked.toSorted()).toEqual(takeIt.map((r) => `${r.method} ${r.path}`).toSorted());
    for (const { method, path: at } of takeIt)
      expect(page("api/requests")).toContain(`\`${method} ${at}\``);
  });

  it("shows answers that fit openapi.json where it does not make them from the schema", () => {
    const shown = routes.filter((r) => r.operation.operationId in answers);
    expect(shown).toHaveLength(Object.keys(answers).length);
    for (const route of shown) {
      const [ok] = Object.entries(route.operation.responses).filter(([s]) => s.startsWith("2"));
      const schema = ok?.[1].content?.["application/json"]?.schema ?? {};
      expect(schemaProblems(schema, sampleAnswer(route, schema), route.path)).toEqual([]);
    }
  });

  it("shows files of a theme with the size of their text", () => {
    const { items } = answers.theme_code as { items: { size: number; text: string | null }[] };
    const texts = items.filter((f) => f.text !== null);
    expect(texts.map((f) => Buffer.byteLength(f.text ?? ""))).toEqual(texts.map((f) => f.size));
  });

  it("says which files a change of the code cannot delete", () => {
    const [, save = ""] = page("reference/themes").split("## Save changed files as a new version");
    expect(save).toContain("`src/sections/hero.astro`");
    expect(save).toContain("`422 invalid_files`");
    expect(save).toContain('"status": "draft"');
    expect(save).toContain('"active": false');
  });

  it("keeps the internal decision numbers of the code to itself", () => {
    for (const { id, markdown } of referencePages())
      expect(markdown.match(/\b(?:A\d{1,2}|WP ?\d+|SHOP-\d+)\b|§/)?.[0], id).toBeUndefined();
  });
});
