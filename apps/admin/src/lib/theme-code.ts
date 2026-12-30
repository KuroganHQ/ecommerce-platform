import type { Schemas } from "./api.ts";

type Version = Pick<Schemas["RevisionSummary"], "id" | "parent_id">;
export type SavedFile = Schemas["CodeFile"];

/** The new content of a file. `null`: the file is deleted. */
export type Change = { text: string } | { base64: string } | null;
export type Changes = Readonly<Record<string, Change>>;

export interface Draft {
  /** The version the changes are made in. */
  base: string;
  /** What the server said the shop was like when its files were read. */
  state: string;
  changes: Changes;
  /** What each changed file held before. `null`: it was not there. */
  was: Readonly<Record<string, string | null>>;
  /** Files that a version published meanwhile had changed too. */
  both: readonly string[];
}

export interface EditorFile {
  path: string;
  size: number;
  locked: boolean;
  unused: boolean;
  text: string | null;
  base64?: string;
  mark?: "new" | "changed";
}

export const hasChanges = (draft: Draft | undefined): draft is Draft =>
  draft !== undefined && Object.keys(draft.changes).length > 0;

const encoder = new TextEncoder();
const byPath = (a: { path: string }, b: { path: string }) => (a.path < b.path ? -1 : 1);

export function currentFiles(saved: readonly SavedFile[], changes: Changes): EditorFile[] {
  const known = new Set(saved.map((f) => f.path));
  const locked = { locked: false, unused: false };
  const written = Object.entries(changes).flatMap(([path, change]): EditorFile[] => {
    if (!change) return [];
    const mark = known.has(path) ? "changed" : "new";
    return "text" in change
      ? [{ path, ...locked, text: change.text, size: encoder.encode(change.text).length, mark }]
      : [
          {
            path,
            ...locked,
            text: null,
            base64: change.base64,
            size: Math.floor((change.base64.replace(/=+$/, "").length * 3) / 4),
            mark,
          },
        ];
  });
  return [
    ...saved
      .filter((f) => changes[f.path] === undefined)
      .map((f): EditorFile => ({ ...f, text: f.text ?? null })),
    ...written,
  ].sort(byPath);
}

/** `changes` with one more; a change that brings the saved content back is none. */
export function withChange(
  saved: readonly SavedFile[],
  changes: Changes,
  path: string,
  change: Change,
): Changes {
  const { [path]: _, ...rest } = changes;
  const original = saved.find((f) => f.path === path);
  const same = change ? "text" in change && original?.text === change.text : original === undefined;
  return same ? rest : { ...rest, [path]: change };
}

export function withoutChange(changes: Changes, path: string): Changes {
  const { [path]: _, ...rest } = changes;
  return rest;
}

const contentOf = (files: readonly SavedFile[], path: string): string | null => {
  const file = files.find((f) => f.path === path);
  return file ? (file.text ?? `binary ${file.size}`) : null;
};

/** The draft with other changes in it, or none when nothing is left of them. */
export function redraft(
  saved: readonly SavedFile[],
  draft: Draft,
  changes: Changes,
): Draft | undefined {
  const paths = Object.keys(changes);
  if (!paths.length) return undefined;
  const was = Object.fromEntries(
    paths.map((p) => [p, p in draft.was ? (draft.was[p] ?? null) : contentOf(saved, p)]),
  );
  return { ...draft, changes, was, both: draft.both.filter((p) => p in changes) };
}

/** Takes a draft over to a version, and names the files that are not what they were before it. */
export function moveDraft(
  draft: Draft,
  to: { revision: { id: string }; state: string; items: readonly SavedFile[] },
): Draft | undefined {
  let changes: Changes = {};
  for (const [path, change] of Object.entries(draft.changes))
    changes = withChange(to.items, changes, path, change);
  const paths = Object.keys(changes);
  const now = Object.fromEntries(paths.map((p) => [p, contentOf(to.items, p)]));
  if (!paths.length) return undefined;
  return {
    base: to.revision.id,
    state: to.state,
    changes,
    was: now,
    both: paths.filter((p) => draft.both.includes(p) || now[p] !== draft.was[p]),
  };
}

export const requestFiles = (changes: Changes): Schemas["FileChange"][] =>
  Object.entries(changes).map(([path, change]) => ({ path, ...change }));

/** Whether what shoppers see now is in `id`: it is that version, or that version came from it. */
export function containsLive(
  versions: readonly Version[],
  live: string | undefined,
  id: string,
): boolean {
  const parents = new Map(versions.map((v) => [v.id, v.parent_id]));
  for (let at: string | null | undefined = id; at; at = parents.get(at))
    if (at === live) return true;
  return live === undefined;
}

export interface TreeRow {
  path: string;
  name: string;
  level: number;
  file?: EditorFile;
  open?: boolean;
  /** A closed folder with changes in it. */
  holdsChanges?: boolean;
}

/** The rows a file tree shows: folders first, and only what is inside the open ones. */
export function treeRows(files: readonly EditorFile[], open: ReadonlySet<string>): TreeRow[] {
  const rows = (dir: string, level: number): TreeRow[] => {
    const inside = files.filter((f) => f.path.startsWith(dir));
    const names = (f: EditorFile) => f.path.slice(dir.length).split("/");
    const folders = [...new Set(inside.flatMap((f) => names(f).slice(0, -1)[0] ?? []))].sort();
    return [
      ...folders.flatMap((name): TreeRow[] => {
        const path = `${dir}${name}/`;
        if (open.has(path)) return [{ path, name, level, open: true }, ...rows(path, level + 1)];
        const holdsChanges = files.some((f) => f.mark && f.path.startsWith(path));
        return [{ path, name, level, open: false, holdsChanges }];
      }),
      ...inside.flatMap((file): TreeRow[] => {
        const [name = "", ...more] = names(file);
        return more.length ? [] : [{ path: file.path, name, level, file }];
      }),
    ];
  };
  return rows("", 1);
}

export const foldersOf = (path: string): string[] =>
  [...path.matchAll(/\//g)].map((slash) => path.slice(0, slash.index + 1));

export interface Match {
  path: string;
  line: number;
  column: number;
  text: string;
}
const MAX_MATCHES = 200;

export function searchFiles(files: readonly EditorFile[], wanted: string): Match[] {
  const query = wanted.toLowerCase();
  const found: Match[] = [];
  if (!query) return found;
  for (const { path, text } of files) {
    if (path.toLowerCase().includes(query)) found.push({ path, line: 0, column: 0, text: "" });
    for (const [i, line] of (text ?? "").split("\n").entries()) {
      if (found.length >= MAX_MATCHES) return found;
      const at = line.toLowerCase().indexOf(query);
      if (at >= 0)
        found.push({ path, line: i + 1, column: at + 1, text: line.slice(Math.max(0, at - 8)) });
    }
  }
  return found;
}

export const slug = (name: string) =>
  name
    .normalize("NFD")
    .replace(/\p{M}/gu, "")
    .toLowerCase()
    .replace(/[^a-z0-9.]+/g, "-")
    .replace(/-*\.-*/g, ".")
    .replace(/^[-.]+|[-.]+$/g, "");

/** `^[a-z][a-z0-9-]{1,39}$`, or nothing when the name has no such key in it. */
export function componentKey(name: string): string | undefined {
  const key = slug(name)
    .replace(/\./g, "-")
    .replace(/^[^a-z]+/, "")
    .slice(0, 40)
    .replace(/-+$/, "");
  return key.length > 1 ? key : undefined;
}

export function newComponent(name: string, key: string): Changes {
  const schema = {
    name: { en: name },
    description: { en: "What this component is for" },
    category: "text",
    settings: [
      { id: "heading", type: "text", label: { en: "Heading" }, max: 60 },
      { id: "text", type: "multiline", label: { en: "Text" }, max: 400 },
    ],
  };
  const path = `src/sections/custom/${key}`;
  return {
    [`${path}.astro`]: {
      text: `---
import SectionHeading from "../../components/SectionHeading.astro";

const { id, settings } = Astro.props;
---

<div class="container-shop">
  {settings.heading && <SectionHeading id={\`\${id}-title\`} title={settings.heading} />}
  {settings.text.map((line: string) => <p class="max-w-prose text-muted-foreground">{line}</p>)}
</div>
`,
    },
    [`${path}.json`]: { text: `${JSON.stringify(schema, null, 2)}\n` },
  };
}

const PICTURE_TYPES: Record<string, string> = {
  avif: "image/avif",
  gif: "image/gif",
  ico: "image/x-icon",
  jpeg: "image/jpeg",
  jpg: "image/jpeg",
  png: "image/png",
  svg: "image/svg+xml",
  webp: "image/webp",
};

export const extension = (path: string) => /\.([a-z0-9]+)$/i.exec(path)?.[1]?.toLowerCase() ?? "";
export const pictureType = (path: string): string | undefined => PICTURE_TYPES[extension(path)];
