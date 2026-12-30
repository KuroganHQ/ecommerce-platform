import { readdir, readFile } from "node:fs/promises";
import path from "node:path";
import { isDeepStrictEqual } from "node:util";
import { COMPONENTS_DIR, readComponents } from "./components.ts";
import { presetProblems } from "./presets.ts";
import { validateTokens } from "./tokens.ts";

/**
 * Theme contract lint (spec §9.1, §12.3 gates). Static checks only; the runtime boundary (A7)
 * is what actually enforces "no foreign fetch" — this catches mistakes early and tells an AI
 * editor why its change was rejected.
 */
export const REQUIRED_ROUTES = [
  "src/pages/index.astro",
  "src/pages/c/[...slug].astro",
  "src/pages/p/[slug].astro",
  "src/pages/search.astro",
  "src/pages/pages/[slug].astro",
  "src/pages/blog/index.astro",
  "src/pages/blog/[slug].astro",
  "src/pages/404.astro",
];

export const BASELINE_SECTIONS = [
  "blog",
  "categories",
  "for_you",
  "hero",
  "products",
  "text_picture",
].map((type) => `src/sections/${type}.astro`);

/** The section file that shows the theme's own components. */
export const COMPONENT_SECTION = "src/sections/component.astro";

const RULES: { id: string; re: RegExp; message: string; files?: RegExp }[] = [
  {
    id: "foreign-fetch",
    re: /\bfetch\(\s*[`'"](https?:)?\/\//,
    message: "fetch to another origin; use @platform/storefront-sdk",
  },
  {
    id: "remote-import",
    re: /\bimport\s*(?:[^'"]*from\s*)?\(?\s*[`'"]https?:/,
    message: "import from a URL",
  },
  {
    id: "websocket",
    re: /\bnew\s+(WebSocket|EventSource)\b/,
    message: "WebSocket/EventSource are not allowed",
  },
  {
    id: "eval",
    re: /\b(eval\s*\(|new\s+Function\s*\()/,
    message: "eval/new Function (blocked by CSP)",
  },
  {
    id: "inline-script",
    re: /<script\b[^>]*\bis:inline\b/,
    message: "is:inline scripts are blocked by the CSP",
  },
  {
    id: "inline-handler",
    re: /<[a-z][^>]*\son[a-z]+\s*=\s*["']/,
    message: "inline event handler attribute (blocked by the CSP)",
  },
  {
    id: "cloudflare-env",
    re: /from\s+["']cloudflare:(?!workers["'])/,
    message: "only cloudflare:workers (env.STOREFRONT) is available",
  },
  // WP2 prompt 8: a client:visible island whose server render is empty has no box to observe
  // and never hydrates. ponytail: flags every client:visible (the default theme uses none);
  // analyse the island's server render if a theme ever needs the directive.
  {
    id: "client-visible",
    re: /\bclient:visible\b/,
    files: /\.astro$/,
    message: "use client:idle; a client:visible island with an empty server render never hydrates",
  },
  {
    id: "cookie-access",
    re: /document\.cookie/,
    message: "themes must not read or write cookies (the SDK owns consent)",
  },
];

// set:html is allowed only for platform-sanitized CMS/product HTML and the JSON-LD helper.
const SET_HTML = /set:html=\{([^}]*)\}/g;
const SET_HTML_OK = /^\s*(jsonLd\(|[\w.]*description_html\s*$|[\w.]*content_html\s*$)/;

export interface Violation {
  file: string;
  line: number;
  rule: string;
  message: string;
}

async function walk(dir: string, rel = ""): Promise<string[]> {
  const out: string[] = [];
  for (const e of await readdir(path.join(dir, rel), { withFileTypes: true }).catch(() => [])) {
    const r = rel ? `${rel}/${e.name}` : e.name;
    if (e.isDirectory()) out.push(...(await walk(dir, r)));
    else if (/\.(astro|ts|tsx|js|jsx|mjs)$/.test(e.name)) out.push(r);
  }
  return out;
}

/**
 * Platform-owned files (§9.1): a theme source may carry them, but only unchanged. The build
 * always uses the platform's copies.
 */
export const PLATFORM_FILES = ["package.json", "astro.config.mjs", "tsconfig.json"] as const;

const readOptional = (p: string) => readFile(p, "utf8").catch(() => null);

/** package.json equality without `name`: platform themes share one locked manifest. */
function sameJson(a: string, b: string | null): boolean {
  const unnamed = (s: string) => {
    const { name: _, ...rest } = JSON.parse(s) ?? {};
    return rest;
  };
  try {
    return isDeepStrictEqual(unnamed(a), unnamed(b ?? "null"));
  } catch {
    return false;
  }
}

export async function lintTheme(
  themeDir: string,
  opts: {
    /** The platform's theme directory: platform-owned files must equal its copies. */
    referenceDir?: string;
    /** @deprecated use `referenceDir`; compares only the dependencies of package.json. */
    referencePackageJson?: string;
  } = {},
): Promise<Violation[]> {
  const v: Violation[] = [];
  const files = new Set(await walk(themeDir, "src").then((fs) => fs));
  for (const route of REQUIRED_ROUTES) {
    if (!files.has(route))
      v.push({
        file: route,
        line: 0,
        rule: "required-route",
        message: "required route is missing",
      });
  }
  if ([...files].some((f) => f.startsWith("src/sections/"))) {
    for (const section of BASELINE_SECTIONS) {
      if (!files.has(section))
        v.push({
          file: section,
          line: 0,
          rule: "required-section",
          message: "a theme with src/sections/ needs a file for this home page section",
        });
    }
  }
  if ([...files].some((f) => f.startsWith(`${COMPONENTS_DIR}/`)) && !files.has(COMPONENT_SECTION))
    v.push({
      file: COMPONENT_SECTION,
      line: 0,
      rule: "required-section",
      message: `a theme with ${COMPONENTS_DIR}/ needs this file to show its components`,
    });
  for (const f of files) {
    const lines = (await readFile(path.join(themeDir, f), "utf8")).split("\n");
    lines.forEach((text, i) => {
      for (const r of RULES)
        if ((!r.files || r.files.test(f)) && r.re.test(text))
          v.push({ file: f, line: i + 1, rule: r.id, message: r.message });
      for (const m of text.matchAll(SET_HTML)) {
        if (!SET_HTML_OK.test(m[1] ?? "")) {
          v.push({
            file: f,
            line: i + 1,
            rule: "set-html",
            message: "set:html only for description_html/content_html or jsonLd()",
          });
        }
      }
    });
  }
  // A6: tokens are schema-validated data.
  const tokens = await readOptional(path.join(themeDir, "theme.tokens.json"));
  try {
    if (tokens === null) throw new Error("theme.tokens.json is missing");
    validateTokens(JSON.parse(tokens));
  } catch (err) {
    v.push({
      file: "theme.tokens.json",
      line: 0,
      rule: "tokens",
      message: err instanceof Error ? err.message : String(err),
    });
  }
  for (const problem of (await readComponents(themeDir)).problems)
    v.push({ ...problem, line: 0, rule: "component" });
  for (const problem of await presetProblems(themeDir))
    v.push({ ...problem, line: 0, rule: "presets" });
  if (opts.referenceDir) {
    for (const f of PLATFORM_FILES) {
      const mine = await readOptional(path.join(themeDir, f));
      if (mine === null) continue;
      const ref = await readOptional(path.join(opts.referenceDir, f));
      const pkg = f === "package.json";
      if (pkg ? !sameJson(mine, ref) : mine !== ref)
        v.push({
          file: f,
          line: 0,
          rule: pkg ? "locked-deps" : "locked-files",
          message: pkg
            ? "package.json is platform-owned: dependencies and scripts cannot change"
            : `${f} is platform-owned and cannot change`,
        });
    }
  }
  if (opts.referencePackageJson) {
    const deps = (p: string) =>
      readFile(p, "utf8").then((s) => {
        const j = JSON.parse(s) as { dependencies?: object; devDependencies?: object };
        return JSON.stringify([j.dependencies ?? {}, j.devDependencies ?? {}]);
      });
    if (
      (await deps(path.join(themeDir, "package.json"))) !== (await deps(opts.referencePackageJson))
    ) {
      v.push({
        file: "package.json",
        line: 0,
        rule: "locked-deps",
        message: "dependencies are platform-owned and cannot change",
      });
    }
  }
  return v;
}
