import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { llms, pages } from "./pages.ts";

const APP = path.join(import.meta.dirname, "..");
const SITE = path.join(APP, "src/content/docs");
const all = pages();

rmSync(SITE, { recursive: true, force: true });
for (const { id, title, description, markdown } of all) {
  const file = path.join(SITE, `${id}.md`);
  mkdirSync(path.dirname(file), { recursive: true });
  const head = `title: ${JSON.stringify(title)}\ndescription: ${JSON.stringify(description)}`;
  writeFileSync(file, `---\n${head}\n---\n\n${markdown}\n`);
}
writeFileSync(
  path.join(APP, "public/llms.txt"),
  `${llms(all, process.env.DOCS_ORIGIN || "http://developers.localhost:8080")}\n`,
);
