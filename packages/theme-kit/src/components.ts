import { readdir, readFile } from "node:fs/promises";
import path from "node:path";

/**
 * Components of a theme: `src/sections/custom/<key>.astro` draws one, `<key>.json` names it and
 * lists its settings. `crates/commerce/src/components/schema.rs` holds the same rules; both are
 * tested with `fixtures/components/schemas.json`.
 */
export const COMPONENTS_DIR = "src/sections/custom";
/** Written by the build: the props of every component, for `astro check` and editors. */
export const COMPONENT_TYPES_FILE = "src/custom-sections.d.ts";

const CATEGORIES = ["banner", "text", "media", "products", "trust", "contact", "other"] as const;
const TYPES = [
  "text",
  "multiline",
  "rich_text",
  "image",
  "url",
  "button",
  "select",
  "toggle",
  "number",
  "products",
  "category",
  "list",
] as const;
type SettingType = (typeof TYPES)[number];

const KEY = /^[a-z][a-z0-9-]{1,39}$/;
const ID = /^[a-z][a-z0-9_]{0,31}$/;
const LOCALE = /^[a-z]{2}(-[A-Z]{2})?$/;
const OPTION = /^[a-z0-9][a-z0-9_-]{0,31}$/;
const MAX_COMPONENTS = 40;
const MAX_SETTINGS = 24;
const MAX_ITEM_SETTINGS = 8;
const MAX_OPTIONS = 12;
const MAX_NUMBER = 1_000_000;
const MAX_FILE_BYTES = 32 * 1024;
const MOST: Partial<Record<SettingType, number>> = {
  text: 200,
  multiline: 2000,
  products: 8,
  list: 12,
};
const FIELDS: Record<SettingType, string[]> = {
  text: ["required", "max"],
  multiline: ["required", "max"],
  rich_text: ["required"],
  image: ["required"],
  url: ["required"],
  button: ["required"],
  select: ["options", "default"],
  toggle: ["default"],
  number: ["min", "max", "default"],
  products: ["required", "max"],
  category: ["required"],
  list: ["required", "max", "item"],
};

export type Texts = Record<string, string>;

export interface Setting {
  id: string;
  type: SettingType;
  label: Texts;
  required?: true;
  min?: number;
  max?: number;
  default?: string | number | boolean;
  options?: { value: string; label: Texts }[];
  item?: Setting[];
}

export interface Component {
  key: string;
  name: Texts;
  description?: Texts;
  category: (typeof CATEGORIES)[number];
  settings: Setting[];
}

type Fields = Record<string, unknown>;

function refuse(at: string, why: string): never {
  throw new Error(`${at}: ${why}`);
}

function fields(input: unknown, at: string, known: string[]): Fields {
  if (typeof input !== "object" || input === null || Array.isArray(input))
    refuse(at, "expected an object");
  const extra = Object.keys(input).find((k) => !known.includes(k));
  if (extra !== undefined) refuse(at, `unknown field ${JSON.stringify(extra)}`);
  return input as Fields;
}

function texts(input: unknown, at: string, max: number): Texts {
  if (typeof input !== "object" || input === null || Array.isArray(input))
    refuse(at, 'expected a text per language, such as {"en": "Heading"}');
  for (const [locale, text] of Object.entries(input)) {
    if (!LOCALE.test(locale)) refuse(at, `${JSON.stringify(locale)} is not a language`);
    if (typeof text !== "string" || !text.trim() || [...text].length > max)
      refuse(`${at}.${locale}`, `expected a text of 1 to ${max} characters`);
  }
  if (!("en" in input)) refuse(`${at}.en`, "the English text is missing");
  return input as Texts;
}

function whole(input: unknown, at: string, min: number, max: number): number {
  if (typeof input !== "number" || !Number.isInteger(input) || input < min || input > max)
    refuse(at, `expected a whole number from ${min} to ${max}`);
  return input;
}

function flag(input: unknown, at: string): boolean {
  if (typeof input !== "boolean") refuse(at, "expected true or false");
  return input;
}

function options(input: unknown, at: string) {
  if (!Array.isArray(input) || input.length < 2 || input.length > MAX_OPTIONS)
    refuse(at, `expected a list of 2 to ${MAX_OPTIONS} options`);
  const seen = new Set<string>();
  return input.map((raw, i) => {
    const here = `${at}[${i}]`;
    const { value, label } = fields(raw, here, ["value", "label"]);
    if (typeof value !== "string" || !OPTION.test(value))
      refuse(`${here}.value`, "expected 1 to 32 of a-z, 0-9, _ and -");
    if (seen.has(value)) refuse(`${here}.value`, `${JSON.stringify(value)} is used twice`);
    seen.add(value);
    return { value, label: texts(label, `${here}.label`, 60) };
  });
}

function setting(raw: unknown, at: string, inList: boolean): Setting {
  const { id, type } = fields(raw, at, Object.keys(Object(raw)));
  if (typeof id !== "string" || !ID.test(id))
    refuse(`${at}.id`, "expected 1 to 32 of a-z, 0-9 and _, starting with a letter");
  if (id.endsWith("_html")) refuse(`${at}.id`, "a name must not end with _html");
  const kind = TYPES.find((t) => t === type);
  if (!kind) refuse(`${at}.type`, `expected one of ${TYPES.join(", ")}`);
  if (kind === "list" && inList) refuse(`${at}.type`, "a list must not hold another list");
  const s = fields(raw, at, ["id", "type", "label", ...FIELDS[kind]]);
  const out: Setting = { id, type: kind, label: texts(s.label, `${at}.label`, 60) };
  if (s.required !== undefined && flag(s.required, `${at}.required`)) out.required = true;
  const most = MOST[kind];
  if (most) out.max = whole(s.max ?? most, `${at}.max`, 1, most);
  if (kind === "toggle") out.default = flag(s.default ?? false, `${at}.default`);
  if (kind === "number") {
    out.min = whole(s.min, `${at}.min`, -MAX_NUMBER, MAX_NUMBER);
    out.max = whole(s.max, `${at}.max`, out.min, MAX_NUMBER);
    out.default = whole(s.default, `${at}.default`, out.min, out.max);
  }
  if (kind === "select") {
    out.options = options(s.options, `${at}.options`);
    const chosen = out.options.find((o) => o.value === s.default);
    if (!chosen) refuse(`${at}.default`, "expected the value of one of the options");
    out.default = chosen.value;
  }
  if (kind === "list") out.item = settings(s.item, `${at}.item`, 1, MAX_ITEM_SETTINGS, true);
  return out;
}

function settings(input: unknown, at: string, min: number, max: number, inList = false) {
  if (!Array.isArray(input) || input.length < min || input.length > max)
    refuse(at, `expected a list of ${min} to ${max} settings`);
  const seen = new Set<string>();
  return input.map((raw, i) => {
    const s = setting(raw, `${at}[${i}]`, inList);
    if (seen.has(s.id)) refuse(`${at}[${i}].id`, `${JSON.stringify(s.id)} is used twice`);
    seen.add(s.id);
    return s;
  });
}

/** The checked component with its defaults filled in, as the manifest carries it. */
export function parseComponent(key: string, input: unknown): Component {
  if (!KEY.test(key))
    refuse("key", "expected 2 to 40 of a-z, 0-9 and -, starting with a letter, as the file name");
  const c = fields(input, "component", ["name", "description", "category", "settings"]);
  const category = CATEGORIES.find((x) => x === c.category);
  return {
    key,
    name: texts(c.name, "name", 60),
    ...(c.description !== undefined && { description: texts(c.description, "description", 200) }),
    category: category ?? refuse("category", `expected one of ${CATEGORIES.join(", ")}`),
    settings: settings(c.settings, "settings", 0, MAX_SETTINGS),
  };
}

/** The components of a theme and what is wrong with them. */
export async function readComponents(
  themeDir: string,
): Promise<{ components: Component[]; problems: { file: string; message: string }[] }> {
  const dir = path.join(themeDir, COMPONENTS_DIR);
  const files = await readdir(dir).catch((err: NodeJS.ErrnoException): string[] => {
    if (err.code === "ENOENT") return [];
    throw err;
  });
  const components: Component[] = [];
  const problems: { file: string; message: string }[] = [];
  for (const name of files.sort()) {
    const file = `${COMPONENTS_DIR}/${name}`;
    const [, key = "", ext] = /^(.*)\.(astro|json)$/.exec(name) ?? [];
    const other = `${key}.${ext === "json" ? "astro" : "json"}`;
    if (!ext) problems.push({ file, message: "only <key>.astro and <key>.json belong here" });
    else if (!files.includes(other))
      problems.push({ file, message: `a component needs both files, ${other} is missing` });
    if (ext !== "json") continue;
    try {
      const text = await readFile(path.join(dir, name), "utf8");
      if (Buffer.byteLength(text) > MAX_FILE_BYTES)
        throw new Error(`larger than ${MAX_FILE_BYTES / 1024} kB`);
      components.push(parseComponent(key, JSON.parse(text)));
    } catch (err) {
      problems.push({ file, message: err instanceof Error ? err.message : String(err) });
    }
  }
  if (components.length > MAX_COMPONENTS)
    problems.push({
      file: COMPONENTS_DIR,
      message: `a theme has at most ${MAX_COMPONENTS} components`,
    });
  return { components, problems };
}

const quoted = (s: string) => JSON.stringify(s);

const TS_TYPE: Record<Exclude<SettingType, "select" | "list">, string> = {
  text: "string",
  multiline: "string[]",
  rich_text: "{ content_html: string }",
  image: "Image",
  url: "string",
  button: "Link",
  toggle: "boolean",
  number: "number",
  products: "ProductCard[]",
  category: "CategoryTile",
};

function shape(list: Setting[], indent: string): string {
  const typeOf = (s: Setting): string => {
    if (s.type === "select") return (s.options ?? []).map((o) => quoted(o.value)).join(" | ");
    if (s.type === "list") return `${shape(s.item ?? [], `${indent}  `)}[]`;
    return TS_TYPE[s.type];
  };
  const always = (s: Setting) =>
    s.required || ["select", "toggle", "number", "multiline", "products", "list"].includes(s.type);
  const lines = list.map(
    (s) =>
      `${indent}  /** ${s.label.en?.replaceAll("*/", "")} */\n${indent}  ${s.id}${always(s) ? "" : "?"}: ${typeOf(s)};`,
  );
  return `{\n${lines.join("\n")}\n${indent}}`;
}

/** What `import type { ComponentProps } from "theme:components"` means in this theme. */
export function componentTypes(components: Component[]): string {
  const entries = components.map((c) => `    ${quoted(c.key)}: ${shape(c.settings, "    ")};`);
  return `// Written by the build from ${COMPONENTS_DIR}/*.json. Do not edit.
declare module "theme:components" {
  import type {
    CategoryTile,
    Image,
    Link,
    ProductCard,
    ShopModel,
  } from "@platform/storefront-sdk/types";

  export interface ComponentSettings {
${entries.join("\n")}
  }

  export interface ComponentProps<K extends keyof ComponentSettings> {
    /** Unique on the page: build the ids of your own elements from it. */
    id: string;
    settings: ComponentSettings[K];
    shop: ShopModel;
  }
}
`;
}
