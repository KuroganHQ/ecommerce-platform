import { cp, mkdir, mkdtemp, rm, symlink, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { choosePreset } from "../../packages/theme-kit/src/presets.ts";
import { themeTokens } from "../../packages/theme-kit/src/vite.ts";

const repo = fileURLToPath(new URL("../..", import.meta.url));
const theme = path.join(repo, "themes/conversion");
const require = createRequire(path.join(theme, "package.json"));
const load = async (name) => import(pathToFileURL(require.resolve(name)).href);

const PAGE = `---
import "virtual:theme-tokens.css";
import "../styles/fonts.css";
import "../styles/global.css";
import { style } from "../lib/theme";
import samples from "../samples.json";
const files = import.meta.glob("../sections/*.astro", { eager: true });
const only = Astro.url.searchParams.get("only");
const sections = samples.sections
  .filter((s) => !only || s.id === only)
  .map((section) => ({ section, Section: files[\`../sections/\${section.type}.astro\`].default }));
---
<!doctype html>
<html lang={samples.shop.locale} style={style}>
  <head><meta charset="utf-8" /><meta name="viewport" content="width=device-width" /><title>Components</title></head>
  <body><main>{sections.map(({ section, Section }) => <Section section={section} shop={samples.shop} />)}</main></body>
</html>
`;

/** Serves sections of the theme in one of its presets, with the contents given in `samples`. */
export async function componentPage(preset, samples) {
  const dir = await mkdtemp(path.join(repo, "themes/.components-"));
  const clean = () => rm(dir, { recursive: true, force: true });
  try {
    for (const part of ["src", "public", "package.json", "tsconfig.json"])
      await cp(path.join(theme, part), path.join(dir, part), { recursive: true });
    await symlink(path.join(theme, "node_modules"), path.join(dir, "node_modules"));
    await cp(path.join(repo, "fixtures/images/demo"), path.join(dir, "public/demo"), {
      recursive: true,
    });
    await choosePreset(dir, preset);
    await rm(path.join(dir, "src/pages"), { recursive: true });
    await mkdir(path.join(dir, "src/pages"));
    await writeFile(path.join(dir, "src/pages/index.astro"), PAGE);
    await writeFile(path.join(dir, "src/samples.json"), JSON.stringify(samples));
    const [{ dev }, { default: solid }, { default: tailwind }] = await Promise.all(
      ["astro", "@astrojs/solid-js", "@tailwindcss/vite"].map(load),
    );
    const server = await dev({
      root: dir,
      configFile: false,
      logLevel: "error",
      output: "server",
      devToolbar: { enabled: false },
      integrations: [solid()],
      server: { host: "127.0.0.1", port: 0 },
      vite: { plugins: [tailwind(), themeTokens()] },
    });
    const close = () => server.stop().then(clean);
    return { url: `http://127.0.0.1:${server.address.port}/`, close };
  } catch (err) {
    await clean();
    throw err;
  }
}
