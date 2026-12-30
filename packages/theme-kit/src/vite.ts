import { readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { COMPONENT_TYPES_FILE, componentTypes, readComponents } from "./components.ts";
import { otherVariants } from "./presets.ts";
import { type ThemeTokens, tokensToCss, validateTokens } from "./tokens.ts";

const ID = "virtual:theme-tokens.css";
const RESOLVED = "/__theme-tokens.css";

const STYLES = "src/styles";
const CODE_NOT_CLASSES = '@source not inline("filter");';

function namedFonts(css: string, tokens: ThemeTokens): string {
  const plain = (family: string) => family.replace(/["']/g, "").trim();
  const named = new Set(Object.values(tokens.fonts).flatMap((list) => list.split(",").map(plain)));
  return css.replace(/@font-face\s*\{[^}]*\}/g, (rule) =>
    named.has(plain(/font-family:([^;}]*)/.exec(rule)?.[1] ?? "")) ? rule : "",
  );
}

async function writeComponentTypes(root: string) {
  const { components, problems } = await readComponents(root);
  const [first] = problems;
  if (first) throw new Error(`${first.file}: ${first.message}`);
  if (!components.length) return;
  const file = path.join(root, COMPONENT_TYPES_FILE);
  const types = componentTypes(components);
  if ((await readFile(file, "utf8").catch(() => "")) !== types) await writeFile(file, types);
}

/**
 * Vite plugin: `import "virtual:theme-tokens.css"` yields the validated `theme.tokens.json` as
 * CSS custom properties, so the JSON file is the single source of truth for theme and checkout.
 * The stylesheet gets the classes and fonts of the chosen preset only.
 * The browser gets Solid's runtime as one chunk: every page loads all of it, and one file is
 * about 850 bytes smaller than four (the product page's script budget).
 */
export function themeTokens(file = "theme.tokens.json") {
  let root = "";
  const tokens = async () =>
    validateTokens(JSON.parse(await readFile(path.resolve(root, file), "utf8")));
  return {
    name: "platform-theme-tokens",
    async configResolved(config: { root: string }) {
      root = config.root;
      await writeComponentTypes(root);
    },
    configEnvironment(name: string) {
      if (name !== "client") return undefined;
      const groups = [{ name: "solid", test: /[\\/]solid-js[\\/]/ }];
      return { build: { rolldownOptions: { output: { codeSplitting: { groups } } } } };
    },
    resolveId(id: string) {
      return id === ID ? RESOLVED : undefined;
    },
    async load(id: string) {
      if (id !== RESOLVED) return undefined;
      return tokensToCss(await tokens());
    },
    transform: {
      order: "pre" as const,
      async handler(code: string, id: string): Promise<string | undefined> {
        const style = path.relative(path.join(root, STYLES), id.split("?")[0] ?? id);
        if (style === "fonts.css") return namedFonts(code, await tokens());
        if (style !== "global.css") return undefined;
        const others = (await otherVariants(root)).map(
          (variant) => `@source not "${path.relative(STYLES, variant)}";`,
        );
        return [namedFonts(code, await tokens()), CODE_NOT_CLASSES, ...others].join("\n");
      },
    },
  };
}
