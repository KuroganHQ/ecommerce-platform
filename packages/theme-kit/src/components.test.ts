import { mkdir, mkdtemp, readFile, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, expect, test } from "vitest";
import {
  COMPONENTS_DIR,
  componentTypes,
  parseComponent,
  readComponents,
  type Setting,
} from "./components.ts";

interface Fixtures {
  good: { key: string; file: unknown; stored: unknown }[];
  bad: { why: string; key?: string; file?: unknown; settings?: Setting[] }[];
}
const { good, bad } = JSON.parse(
  await readFile(new URL("../../../fixtures/components/schemas.json", import.meta.url), "utf8"),
) as Fixtures;

describe("the schema of a component (the API tests the same file)", () => {
  test.each(good)("$key is read with its defaults", ({ key, file, stored }) => {
    const read = parseComponent(key, file);
    expect(read).toEqual(stored);
    const { key: _, ...again } = read;
    expect(JSON.stringify(parseComponent(key, again))).toBe(JSON.stringify(read));
  });

  test.each(bad)("refused: $why", ({ why, key = "ab", file, settings }) => {
    const input = file ?? { name: { en: "A" }, category: "text", settings };
    expect(() => parseComponent(key, input)).toThrow(new Error(why));
  });
});

async function theme(files: Record<string, string>) {
  const dir = await mkdtemp(path.join(tmpdir(), "shop294-"));
  await mkdir(path.join(dir, COMPONENTS_DIR), { recursive: true });
  for (const [name, text] of Object.entries(files))
    await writeFile(path.join(dir, COMPONENTS_DIR, name), text);
  return dir;
}
const plain = JSON.stringify({ name: { en: "A" }, category: "text", settings: [] });

test("a component is a pair of files; a problem names its file", async () => {
  const dir = await theme({
    "good.json": plain,
    "good.astro": "",
    "alone.json": plain,
    "bare.astro": "",
    "broken.json": "{",
    "broken.astro": "",
    "helper.ts": "",
  });
  const { components, problems } = await readComponents(dir);
  expect(components.map((c) => c.key)).toEqual(["alone", "good"]);
  expect(problems.map((p) => p.file.replace(`${COMPONENTS_DIR}/`, ""))).toEqual([
    "alone.json",
    "bare.astro",
    "broken.json",
    "helper.ts",
  ]);
  expect(problems[0]?.message).toContain("alone.astro is missing");
});

test("a theme has at most 40 components, each file at most 32 kB", async () => {
  const many = Array.from({ length: 41 }, (_, i) => `c${i}`);
  const dir = await theme(
    Object.fromEntries(
      many.flatMap((k) => [
        [`${k}.json`, plain],
        [`${k}.astro`, ""],
      ]),
    ),
  );
  expect((await readComponents(dir)).problems).toEqual([
    { file: COMPONENTS_DIR, message: "a theme has at most 40 components" },
  ]);
  const large = await theme({ "ab.json": plain + " ".repeat(33_000), "ab.astro": "" });
  expect((await readComponents(large)).problems).toMatchObject([{ message: "larger than 32 kB" }]);
});

test("a theme without components has none", async () => {
  const dir = await mkdtemp(path.join(tmpdir(), "shop294-"));
  expect(await readComponents(dir)).toEqual({ components: [], problems: [] });
});

test("the types say which settings can be missing", () => {
  const types = componentTypes(good.map(({ key, file }) => parseComponent(key, file)));
  for (const line of [
    '"logo-strip": {',
    "heading?: string;",
    "story: string[];",
    "body?: { content_html: string };",
    'look: "plain" | "2x";',
    "goods: ProductCard[];",
    "shelf?: CategoryTile;",
    "image: Image;",
  ])
    expect(types).toContain(line);
});
