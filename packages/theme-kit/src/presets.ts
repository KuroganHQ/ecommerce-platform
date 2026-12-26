import { readdir, readFile, stat, writeFile } from "node:fs/promises";
import path from "node:path";
import { type ThemeTokens, TOKEN_KEY, validateTokens } from "./tokens.ts";

/**
 * Presets of a theme (docs/decisions/theme-presets.md): `src/theme/presets.json` is the one list,
 * `src/theme/active.json` the chosen entry. The API reads both, so a new preset is a new entry,
 * its variants and its picture, and no platform code.
 */
export const REGISTRY_FILE = "src/theme/presets.json";
export const ACTIVE_FILE = "src/theme/active.json";
const LOCALES = ["cs", "sk", "en"] as const;
const VALUE = /^[a-zA-Z0-9.%() -]{1,64}$/;

export type Texts = Record<(typeof LOCALES)[number], string>;

export interface Preset {
  key: string;
  name: Texts;
  /** Which shops it is for, in one sentence. */
  audience: Texts;
  /** Part of the theme → the variant that lays it out: `src/variants/<part>/<variant>`. */
  variants: Record<string, string>;
  /** CSS variables of the storefront that a merchant does not set (weights, button corners). */
  style: Record<string, string>;
  tokens: ThemeTokens;
}

function record(input: unknown, at: string): Record<string, unknown> {
  if (typeof input !== "object" || input === null || Array.isArray(input))
    throw new Error(`${at}: expected an object`);
  return input as Record<string, unknown>;
}

function strings(input: unknown, at: string, value: RegExp): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(record(input, at))) {
    if (!TOKEN_KEY.test(k)) throw new Error(`${at}: invalid key ${JSON.stringify(k)}`);
    if (typeof v !== "string" || !value.test(v))
      throw new Error(`${at}.${k}: invalid value ${JSON.stringify(v)}`);
    out[k] = v;
  }
  return out;
}

function texts(input: unknown, at: string): Texts {
  const given = record(input, at);
  const text = (locale: string) => {
    const v = given[locale];
    if (typeof v !== "string" || !v.trim()) throw new Error(`${at}.${locale}: missing text`);
    return v;
  };
  return { cs: text("cs"), sk: text("sk"), en: text("en") };
}

const parts = (variants: Record<string, string>) => Object.keys(variants).sort().join(", ");

export function validatePresets(input: unknown): Preset[] {
  if (!Array.isArray(input) || input.length === 0) throw new Error("presets: expected a list");
  const presets = input.map((raw, i): Preset => {
    const p = record(raw, `presets[${i}]`);
    const { key } = p;
    if (typeof key !== "string" || !TOKEN_KEY.test(key))
      throw new Error(`presets[${i}]: invalid key ${JSON.stringify(key)}`);
    return {
      key,
      name: texts(p.name, `${key}.name`),
      audience: texts(p.audience, `${key}.audience`),
      variants: strings(p.variants, `${key}.variants`, TOKEN_KEY),
      style: strings(p.style, `${key}.style`, VALUE),
      tokens: validateTokens(p.tokens),
    };
  });
  const keys = presets.map((p) => p.key);
  if (new Set(keys).size !== keys.length) throw new Error("presets: a key is used twice");
  const [first] = presets;
  for (const p of presets) {
    if (first && parts(p.variants) !== parts(first.variants))
      throw new Error(`${p.key}.variants: expected ${parts(first.variants)}`);
  }
  return presets;
}

const json = async (file: string) => JSON.parse(await readFile(file, "utf8")) as unknown;

export const readPresets = async (themeDir: string) =>
  validatePresets(await json(path.join(themeDir, REGISTRY_FILE)));

const exists = (themeDir: string, file: string) =>
  stat(path.join(themeDir, file)).then(
    () => true,
    () => false,
  );

export async function otherVariants(themeDir: string): Promise<string[]> {
  if (!(await exists(themeDir, REGISTRY_FILE))) return [];
  const active = await json(path.join(themeDir, ACTIVE_FILE));
  const chosen = strings(record(active, "active").variants, "active.variants", TOKEN_KEY);
  const others: string[] = [];
  for (const [part, variant] of Object.entries(chosen)) {
    const dir = `src/variants/${part}`;
    for (const entry of (await readdir(path.join(themeDir, dir))).sort())
      if (entry.split(".")[0] !== variant) others.push(`${dir}/${entry}`);
  }
  return others;
}

export async function presetProblems(
  themeDir: string,
): Promise<{ file: string; message: string }[]> {
  if (!(await exists(themeDir, REGISTRY_FILE))) return [];
  const problems: { file: string; message: string }[] = [];
  const attempt = async <T>(file: string, read: () => Promise<T>): Promise<T | undefined> => {
    try {
      return await read();
    } catch (err) {
      problems.push({ file, message: err instanceof Error ? err.message : String(err) });
    }
  };
  const missing = async (variants: Record<string, string>) => {
    const out: string[] = [];
    for (const [part, variant] of Object.entries(variants)) {
      const found = await readdir(path.join(themeDir, "src/variants", part)).catch(() => []);
      if (!found.some((f) => f === variant || f === `${variant}.astro`))
        out.push(`no src/variants/${part}/${variant}`);
    }
    return out;
  };
  const presets = await attempt(REGISTRY_FILE, () => readPresets(themeDir));
  for (const p of presets ?? []) {
    const wrong = await missing(p.variants);
    if (!(await exists(themeDir, `public/presets/${p.key}.webp`)))
      wrong.push(`no picture public/presets/${p.key}.webp`);
    for (const w of wrong) problems.push({ file: REGISTRY_FILE, message: `${p.key}: ${w}` });
  }
  await attempt(ACTIVE_FILE, async () => {
    const active = record(await json(path.join(themeDir, ACTIVE_FILE)), "active");
    strings(active.style, "active.style", VALUE);
    record(active.overrides, "active.overrides");
    const wrong = await missing(strings(active.variants, "active.variants", TOKEN_KEY));
    if (presets && !presets.some((p) => p.key === active.preset))
      wrong.push(`unknown preset ${JSON.stringify(active.preset)}`);
    if (wrong.length) throw new Error(wrong.join("; "));
  });
  return problems;
}

export async function choosePreset(themeDir: string, key: string): Promise<void> {
  const preset = (await readPresets(themeDir)).find((p) => p.key === key);
  if (!preset) throw new Error(`unknown preset ${JSON.stringify(key)}`);
  const { variants, style, tokens } = preset;
  const write = (file: string, data: unknown) =>
    writeFile(path.join(themeDir, file), `${JSON.stringify(data, null, 2)}\n`);
  await write(ACTIVE_FILE, { preset: key, variants, style, overrides: {} });
  await write("theme.tokens.json", tokens);
}
