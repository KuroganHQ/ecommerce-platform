import { cp, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "vitest";
import { lintTheme } from "./lint.ts";

const DEFAULT_THEME = fileURLToPath(new URL("../../../themes/conversion", import.meta.url));
const CONVERSION_THEME = fileURLToPath(new URL("../../../themes/conversion", import.meta.url));

async function copyTheme() {
  const dir = await mkdtemp(path.join(tmpdir(), "wp2-lint-"));
  for (const part of ["src", "public"])
    await cp(path.join(DEFAULT_THEME, part), path.join(dir, part), { recursive: true });
  await cp(path.join(DEFAULT_THEME, "package.json"), path.join(dir, "package.json"));
  await cp(path.join(DEFAULT_THEME, "theme.tokens.json"), path.join(dir, "theme.tokens.json"));
  return dir;
}

test("the default theme passes its own contract", async () => {
  expect(await lintTheme(DEFAULT_THEME, { referenceDir: DEFAULT_THEME })).toEqual([]);
});

test("every platform theme passes against the other's platform files (only the name differs)", async () => {
  expect(await lintTheme(CONVERSION_THEME, { referenceDir: DEFAULT_THEME })).toEqual([]);
  expect(await lintTheme(DEFAULT_THEME, { referenceDir: CONVERSION_THEME })).toEqual([]);
});

test("a theme renders every home page section or none from its own files", async () => {
  const dir = await copyTheme();
  await rm(path.join(dir, "src/sections/blog.astro"));
  expect(await lintTheme(dir)).toMatchObject([
    { file: "src/sections/blog.astro", rule: "required-section" },
  ]);
  await rm(path.join(dir, "src/sections"), { recursive: true });
  expect(await lintTheme(dir)).toEqual([]);
});

test("a component with a bad schema, or without the file that shows components, is refused", async () => {
  const dir = await copyTheme();
  await rm(path.join(dir, "src/sections/component.astro"), { force: true });
  await mkdir(path.join(dir, "src/sections/custom"), { recursive: true });
  await writeFile(path.join(dir, "src/sections/custom/bad-one.astro"), "");
  await writeFile(
    path.join(dir, "src/sections/custom/bad-one.json"),
    JSON.stringify({ name: { en: "A" }, category: "text", settings: [{ id: "a", type: "html" }] }),
  );
  expect(await lintTheme(dir)).toMatchObject([
    { file: "src/sections/component.astro", rule: "required-section" },
    {
      file: "src/sections/custom/bad-one.json",
      rule: "component",
      message: expect.stringMatching(/^settings\[0\]\.type: expected one of/),
    },
  ]);
});

test("platform-owned files and tokens are locked (A6, §9.1)", async () => {
  const dir = await copyTheme();
  // Same JSON, other formatting: fine. Missing platform files: fine (the build overlays them).
  const pkg = JSON.parse(await readFile(path.join(DEFAULT_THEME, "package.json"), "utf8"));
  await writeFile(path.join(dir, "package.json"), JSON.stringify(pkg));
  expect(await lintTheme(dir, { referenceDir: DEFAULT_THEME })).toEqual([]);

  pkg.scripts.build = "node steal.js";
  await writeFile(path.join(dir, "package.json"), JSON.stringify(pkg));
  await writeFile(path.join(dir, "astro.config.mjs"), "export default {}\n");
  await writeFile(
    path.join(dir, "theme.tokens.json"),
    '{"colors":{"x":"url(//e)"},"fonts":{},"radius":{}}',
  );
  const found = (await lintTheme(dir, { referenceDir: DEFAULT_THEME })).map(
    (v) => `${v.file}:${v.rule}`,
  );
  expect(found.sort()).toEqual([
    "astro.config.mjs:locked-files",
    "package.json:locked-deps",
    "theme.tokens.json:tokens",
  ]);
});

test("flags foreign fetch, set:html on arbitrary data, inline handlers, cookies and new deps", async () => {
  const dir = await copyTheme();
  await writeFile(
    path.join(dir, "src/pages/evil.astro"),
    [
      '---\nconst r = await fetch("https://tracker.example/x");\n---',
      "<div set:html={Astro.url.searchParams.get('x')} />",
      '<button onclick="alert(1)">x</button>',
      "<RecentlyViewed client:visible />",
      "<script>document.cookie = 'a=1'</script>",
    ].join("\n"),
  );
  await writeFile(
    path.join(dir, "package.json"),
    JSON.stringify({ dependencies: { "left-pad": "1.0.0" } }),
  );
  const rules = (await lintTheme(dir, { referenceDir: DEFAULT_THEME })).map((v) => v.rule);
  expect(rules).toEqual(
    expect.arrayContaining([
      "foreign-fetch",
      "set-html",
      "inline-handler",
      "cookie-access",
      "client-visible",
      "locked-deps",
    ]),
  );
});
