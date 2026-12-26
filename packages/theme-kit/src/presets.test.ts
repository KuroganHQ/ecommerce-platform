import { cp, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "vitest";
import { lintTheme } from "./lint.ts";
import { choosePreset, otherVariants, readPresets, validatePresets } from "./presets.ts";

const THEME = fileURLToPath(new URL("../../../themes/conversion", import.meta.url));

async function copyTheme() {
  const dir = await mkdtemp(path.join(tmpdir(), "presets-"));
  for (const part of ["src", "public", "theme.tokens.json", "package.json"])
    await cp(path.join(THEME, part), path.join(dir, part), { recursive: true });
  return dir;
}

const read = async (dir: string, file: string) =>
  JSON.parse(await readFile(path.join(dir, file), "utf8"));

test("the default theme ships as its first preset, unchanged", async () => {
  const [first] = await readPresets(THEME);
  expect(await read(THEME, "theme.tokens.json")).toEqual(first?.tokens);
  expect(await read(THEME, "src/theme/active.json")).toEqual({
    preset: first?.key,
    variants: first?.variants,
    style: first?.style,
    overrides: {},
  });
});

test("every preset can be chosen, passes the contract and has the same tokens to set", async () => {
  const dir = await copyTheme();
  const presets = await readPresets(dir);
  const names = (t: object) => Object.values(t).map((group) => Object.keys(group).sort());
  for (const preset of presets) {
    await choosePreset(dir, preset.key);
    expect(await lintTheme(dir)).toEqual([]);
    expect(await read(dir, "theme.tokens.json")).toEqual(preset.tokens);
    expect(names(preset.tokens)).toEqual(names(presets[0]?.tokens ?? {}));
  }
  await expect(choosePreset(dir, "nope")).rejects.toThrow("unknown preset");
});

test("the lint names a preset without its variant, picture or text", async () => {
  const dir = await copyTheme();
  const file = path.join(dir, "src/theme/presets.json");
  const presets = await read(dir, "src/theme/presets.json");
  const extra = {
    ...presets[0],
    key: "extra",
    variants: { ...presets[0].variants, header: "none" },
  };
  await writeFile(file, JSON.stringify([...presets, extra]));
  const reasons = (await lintTheme(dir)).map((v) => `${v.rule} ${v.message}`);
  expect(reasons).toEqual([
    "presets extra: no src/variants/header/none",
    "presets extra: no picture public/presets/extra.webp",
  ]);
  expect(() => validatePresets([{ ...presets[0], name: { cs: "Základ" } }])).toThrow("name.sk");
  expect(() => validatePresets([presets[0], presets[0]])).toThrow("used twice");
  expect(() =>
    validatePresets([{ ...presets[0], style: { "button-radius": "url(//evil)" } }]),
  ).toThrow("invalid value");
});

test("a theme from before the presets still passes", async () => {
  const dir = await copyTheme();
  await rm(path.join(dir, "src/theme"), { recursive: true });
  expect((await lintTheme(dir)).filter((v) => v.rule === "presets")).toEqual([]);
});

test("an uploaded theme may have its own src/theme folder", async () => {
  const dir = await copyTheme();
  await rm(path.join(dir, "src/theme"), { recursive: true });
  await mkdir(path.join(dir, "src/theme"));
  await writeFile(path.join(dir, "src/theme/colors.ts"), "export const accent = 1;\n");
  await writeFile(path.join(dir, "src/theme/active.json"), '["home"]');
  expect((await lintTheme(dir)).filter((v) => v.rule === "presets")).toEqual([]);
  expect(await otherVariants(dir)).toEqual([]);
});
