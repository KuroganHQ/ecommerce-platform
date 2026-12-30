import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { limits } from "./facts.ts";
import { type Page, referencePages } from "./reference.ts";
import { chapters } from "./sidebar.ts";
import {
  bodyTable,
  budgetTable,
  categoryList,
  errorTable,
  eventTable,
  exchangeErrorTable,
  mediaList,
  personalList,
  repeatableList,
  requiredRoutes,
  requiredSections,
  ruleTable,
  scopeTable,
  settingTable,
} from "./tables.ts";

const APP = path.join(import.meta.dirname, "..");
const PAGES = path.join(APP, "pages");
const LANGUAGES: Record<string, string> = {
  ".astro": "astro",
  ".json": "json",
  ".mjs": "js",
  ".php": "php",
  ".py": "python",
  ".ts": "ts",
};

const parts: Record<string, () => string> = {
  scopes: scopeTable,
  events: eventTable,
  errors: errorTable,
  repeatable: repeatableList,
  bodies: bodyTable,
  exchangeErrors: exchangeErrorTable,
  personal: personalList,
  settings: settingTable,
  categories: categoryList,
  media: mediaList,
  requiredRoutes,
  requiredSections,
  rules: ruleTable,
  budget: budgetTable,
};

function fill(name: string, page: string): string {
  const file = name.replace(/^file /, "");
  if (file !== name) {
    const text = readFileSync(path.join(APP, "samples", file), "utf8").trimEnd();
    return `\`\`\`${LANGUAGES[path.extname(file)] ?? ""} title="${path.basename(file)}"\n${text}\n\`\`\``;
  }
  const value = parts[name]?.() ?? limits[name];
  if (value === undefined) throw new Error(`${page}: nothing fills {{${name}}}`);
  return value;
}

function read(file: string): Page {
  const [, head = "", body = ""] =
    /^---\n(.*?)\n---\n(.*)$/s.exec(readFileSync(path.join(PAGES, file), "utf8")) ?? [];
  const fields = Object.fromEntries(
    head.split("\n").map((l) => [l.slice(0, l.indexOf(":")), l.slice(l.indexOf(":") + 1).trim()]),
  );
  if (!fields.title || !fields.description)
    throw new Error(`${file} needs a title and description`);
  return {
    id: file.replace(/(\/index)?\.md$/, ""),
    title: fields.title,
    description: fields.description,
    markdown: body.trim().replaceAll(/\{\{([^}]+)\}\}/g, (_, name: string) => fill(name, file)),
  };
}

export function pages(): Page[] {
  const written = readdirSync(PAGES, { recursive: true, encoding: "utf8" })
    .filter((f) => f.endsWith(".md"))
    .map(read);
  const listed = chapters.flatMap((c) => c.items);
  const lost = written.find((p) => !listed.includes(p.id));
  if (lost) throw new Error(`scripts/sidebar.ts does not list ${lost.id}`);
  return [...written, ...referencePages()];
}

export function llms(all: Page[], origin: string): string {
  const line = (id: string) => {
    const page = all.find((p) => p.id === id);
    if (!page) throw new Error(`no page ${id}`);
    return `- [${page.title}](${origin}/${page.id}.md): ${page.description}`;
  };
  const groups = [
    ...chapters.map((c) => ({ label: c.label, ids: c.items })),
    { label: "Reference", ids: all.filter((p) => p.id.startsWith("reference/")).map((p) => p.id) },
  ];
  return [
    "# EU Commerce Platform for developers",
    "> How to work with a shop of the platform from your own program: themes, the Admin API, webhooks and apps.",
    "Every page is also a Markdown file: put .md in place of the last slash of its address.",
    ...groups.map((g) => `## ${g.label}\n\n${g.ids.map(line).join("\n")}`),
  ].join("\n\n");
}
