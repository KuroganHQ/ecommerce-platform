import { resources, scopes } from "./reference.ts";

export const chapters = [
  { label: "Start here", items: ["index"] },
  {
    label: "Themes",
    items: [
      "themes",
      "themes/components",
      "themes/files",
      "themes/checks",
      "themes/code-editor",
      "themes/github",
    ],
  },
  { label: "API", items: ["api", "api/keys", "api/requests", "api/errors"] },
  { label: "Webhooks", items: ["webhooks", "webhooks/signature", "webhooks/events"] },
  { label: "Apps", items: ["apps", "apps/install"] },
];

const areas: string[] = [...new Set(scopes.map((scope) => scope.split(":")[0] ?? ""))];

const reference = areas.flatMap(
  (area): (string | { label: string; collapsed: boolean; items: string[] })[] => {
    const pages = resources.filter((r) => r.area === area).map((r) => `reference/${r.slug}`);
    const label = area.charAt(0).toUpperCase() + area.slice(1);
    return pages.length > 1 ? [{ label, collapsed: true, items: pages }] : pages;
  },
);

export const sidebar = [...chapters, { label: "Reference", collapsed: true, items: reference }];
