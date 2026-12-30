import { readdirSync, readFileSync } from "node:fs";
import { experimental_AstroContainer as AstroContainer } from "astro/container";
import { expect, test } from "vitest";
import {
  type Component,
  parseComponent,
  type Setting,
} from "../../../packages/theme-kit/src/components.ts";
import { photo, SAMPLES, shop } from "../../../scripts/lib/component-samples.mjs";
import Section from "../src/sections/component.astro";

const dir = new URL("../src/sections/custom/", import.meta.url);
const components = readdirSync(dir)
  .filter((file) => file.endsWith(".json"))
  .map((file) =>
    parseComponent(file.slice(0, -5), JSON.parse(readFileSync(new URL(file, dir), "utf8"))),
  );

async function show(component: Component, settings: object, request?: Request) {
  const container = await AstroContainer.create();
  const section = { id: "s-1", type: "component", component: component.key, settings };
  return container.renderToString(Section, {
    props: { section, shop },
    ...(request && { request }),
  });
}

const [product] = SAMPLES["shop-the-look"].products;
const least = (settings: Setting[]): object =>
  Object.fromEntries(
    settings.flatMap((s): [string, unknown][] => {
      if (s.default !== undefined) return [[s.id, s.default]];
      if (s.type === "multiline") return [[s.id, s.required ? [`the ${s.id}`] : []]];
      if (s.type === "list") return [[s.id, s.required ? [least(s.item ?? [])] : []]];
      if (s.type === "products") return [[s.id, s.required ? [product] : []]];
      if (!s.required) return [];
      if (s.type === "image") return [[s.id, photo("tee-ink")]];
      return [[s.id, s.type === "url" ? "https://example.com/" : `the ${s.id}`]];
    }),
  );

test.each(components.map((c) => [c.key, c] as const))(
  "%s speaks every language of the admin and has a sample for its picture",
  (key, component) => {
    const labels = (settings: Setting[]): object[] =>
      settings.flatMap((s) => [
        s.label,
        ...(s.options ?? []).map((o) => o.label),
        ...labels(s.item ?? []),
      ]);
    for (const texts of [component.name, component.description, ...labels(component.settings)])
      expect(Object.keys(texts ?? {}).sort()).toEqual(["cs", "en", "sk"]);
    expect(Object.keys(SAMPLES)).toContain(key);
  },
);

test.each(components.map((c) => [c.key, c] as const))(
  "%s shows only what is there when all but the required settings are missing",
  async (_key, component) => {
    const page = await show(component, least(component.settings));
    const html = page.replace(/<article[\s\S]*?<\/article>/g, "");
    expect(html).not.toMatch(/undefined|null|NaN|\[object/);
    expect(html).not.toMatch(/<(h2|h3|p|a|div|span|button|figcaption|dl|ul|ol)\b[^>]*>\s*<\/\1>/);
    for (const link of html.match(/<a\b[\s\S]*?<\/a>/g) ?? [])
      expect(link.replace(/<[^>]*>/g, "").trim() || /alt="[^"]+"/.exec(link)).toBeTruthy();
  },
);

test("a comparison says yes and no in words and leaves a missing value empty", async () => {
  const comparison = components.find((c) => c.key === "comparison");
  if (!comparison) throw new Error("no comparison");
  const html = await show(comparison, {
    columns: [{ name: "Basic" }, { name: "Henley" }],
    rows: [{ label: "Pocket", first: "+", second: " - ", third: "not shown" }, { label: "Weight" }],
  });
  expect(html).toContain(shop.messages["common.yes"]);
  expect(html).toContain(shop.messages["common.no"]);
  expect(html).not.toContain("not shown");
});

test("a video opens on its own site, and the page says on which", async () => {
  const video = components.find((c) => c.key === "video");
  if (!video) throw new Error("no video");
  const html = await show(video, { ...SAMPLES.video, video: "https://www.youtube.com/watch?v=x" });
  expect(html).toMatch(/<a href="https:\/\/www\.youtube\.com[^>]*rel="noopener"/);
  expect(html).toContain("youtube.com</p>");
  expect(html).not.toMatch(/<iframe|<video|<script/);
});

test("a sign-up comes back to its own section, which says how it went", async () => {
  const newsletter = components.find((c) => c.key === "newsletter");
  if (!newsletter) throw new Error("no newsletter");
  expect(await show(newsletter, SAMPLES.newsletter)).toMatch(
    /<input type="hidden" name="section" value="s-1"/,
  );
  const outcome = (query: string) =>
    show(newsletter, SAMPLES.newsletter, new Request(`https://shop.example/${query}`));
  expect(await outcome("?newsletter=ok")).toMatch(/<p role="status"[^>]*>[^<]+<\/p>/);
  expect(await outcome("?newsletter=invalid")).toMatch(/<p id="s-1-error" role="alert"[^>]*>[^<]+/);
});
