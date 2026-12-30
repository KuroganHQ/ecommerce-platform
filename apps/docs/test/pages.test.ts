import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { events, limits, sharedErrors, source } from "../scripts/facts.ts";
import { llms, pages } from "../scripts/pages.ts";
import { bodyOf, referencePages, routes, type Schema, scopes } from "../scripts/reference.ts";
import { bodies } from "../scripts/sample-bodies.ts";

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
    expect(sharedErrors().get("missing_scope")).toBe(403);
    expect(page("api/errors")).toContain("| 429 | `rate_limited` |");
    expect(page("api/requests")).toContain(`${limits["keys.perSecond"]} a second`);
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

describe("the image", () => {
  it("copies every file of the platform that the docs are made from", () => {
    const read = readFileSync(path.join(import.meta.dirname, "../scripts/facts.ts"), "utf8");
    const dockerfile = readFileSync(path.join(import.meta.dirname, "../Dockerfile"), "utf8");
    const files = [...read.matchAll(/"((?:crates|packages|themes)\/[^"]+)"/g)].map(([, f]) => f);
    expect(files.length).toBeGreaterThan(5);
    for (const file of files) expect(dockerfile).toContain(file);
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
  const type = Number.isInteger(value) ? "integer" : typeof value;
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
    const used = routes.filter((r) => bodyOf(r)?.type === "application/json");
    const problems = used.flatMap((r) =>
      schemaProblems(
        bodyOf(r)?.schema ?? {},
        bodies[r.operation.operationId],
        r.operation.operationId,
      ),
    );
    expect(problems).toEqual([]);
    const names = used.map((r) => r.operation.operationId);
    expect(Object.keys(bodies).filter((name) => !names.includes(name))).toEqual([]);
  });

  it("keeps the internal decision numbers of the code to itself", () => {
    for (const { id, markdown } of referencePages())
      expect(markdown.match(/\b(?:A\d{1,2}|WP ?\d+|SHOP-\d+)\b|§/)?.[0], id).toBeUndefined();
  });
});
