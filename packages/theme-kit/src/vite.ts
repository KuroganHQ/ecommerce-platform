import { readFile } from "node:fs/promises";
import path from "node:path";
import { otherVariants } from "./presets.ts";
import { tokensToCss, validateTokens } from "./tokens.ts";

const ID = "virtual:theme-tokens.css";
const RESOLVED = "/__theme-tokens.css";

const STYLES = "src/styles";

/**
 * Vite plugin: `import "virtual:theme-tokens.css"` yields the validated `theme.tokens.json` as
 * CSS custom properties, so the JSON file is the single source of truth for theme and checkout.
 * The stylesheet gets the classes of the chosen preset only.
 */
export function themeTokens(file = "theme.tokens.json") {
  let root = "";
  return {
    name: "platform-theme-tokens",
    configResolved(config: { root: string }) {
      root = config.root;
    },
    resolveId(id: string) {
      return id === ID ? RESOLVED : undefined;
    },
    async load(id: string) {
      if (id !== RESOLVED) return undefined;
      const tokens = JSON.parse(await readFile(path.resolve(root, file), "utf8"));
      return tokensToCss(validateTokens(tokens));
    },
    transform: {
      // Before Tailwind reads the stylesheet, whatever the order of the plugins.
      order: "pre" as const,
      async handler(code: string, id: string): Promise<string | undefined> {
        const style = path.relative(path.join(root, STYLES), id.split("?")[0] ?? id);
        if (style !== "global.css") return undefined;
        const others = (await otherVariants(root)).map(
          (variant) => `@source not "${path.relative(STYLES, variant)}";`,
        );
        return [code, ...others].join("\n");
      },
    },
  };
}
