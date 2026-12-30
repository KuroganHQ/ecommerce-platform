import { describe, expect, test } from "vitest";
import { parseComponent } from "../../../../packages/theme-kit/src/components.ts";
import {
  type Changes,
  componentKey,
  containsLive,
  currentFiles,
  foldersOf,
  moveDraft,
  newComponent,
  redraft,
  requestFiles,
  type SavedFile,
  searchFiles,
  showsComponents,
  slug,
  treeRows,
  withChange,
} from "./theme-code.ts";

const file = (
  path: string,
  text: string | null = path,
  more: Partial<SavedFile> = {},
): SavedFile => ({
  path,
  size: 1,
  locked: false,
  unused: false,
  text,
  ...more,
});
const PAGE = "src/pages/index.astro";
const saved = [
  file("package.json", "{}", { locked: true }),
  file("public/logo.png", null),
  file(PAGE, "<h1>Hi</h1>\n<p>there</p>"),
  file("src/components/Card.astro"),
];

describe("changes", () => {
  test("the files are the saved ones with the changes in them", () => {
    const changes = {
      [PAGE]: { text: "é" },
      "public/new.png": { base64: btoa("four") },
      "src/components/Card.astro": null,
    };
    expect(currentFiles(saved, changes).map((f) => [f.path, f.mark, f.size])).toEqual([
      ["package.json", undefined, 1],
      ["public/logo.png", undefined, 1],
      ["public/new.png", "new", 4],
      [PAGE, "changed", 2],
    ]);
    expect(requestFiles(changes)).toEqual([
      { path: PAGE, text: "é" },
      { path: "public/new.png", base64: btoa("four") },
      { path: "src/components/Card.astro" },
    ]);
  });

  test("bringing the saved text back leaves no change", () => {
    const changed = withChange(saved, {}, PAGE, { text: "x" });
    expect(Object.keys(changed)).toEqual([PAGE]);
    expect(withChange(saved, changed, PAGE, { text: "<h1>Hi</h1>\n<p>there</p>" })).toEqual({});
    const added = withChange(saved, {}, "src/a.ts", { text: "" });
    expect(Object.keys(added)).toEqual(["src/a.ts"]);
    expect(withChange(saved, added, "src/a.ts", null)).toEqual({});
  });
});

describe("another version was published meanwhile", () => {
  const theirs = [
    file(PAGE, "<h1>Theirs</h1>"),
    file("src/components/Card.astro", "new card"),
    file("src/a.ts", "a"),
  ];

  const to = { revision: { id: "14" }, state: "after", items: theirs };
  const draftOf = (changes: Changes) => {
    const empty = {
      base: "12",
      state: "before",
      changes: {},
      textBefore: {},
      changedOnBothSides: [],
    };
    const draft = redraft(saved, empty, changes);
    if (!draft) throw new Error("no changes");
    return draft;
  };

  test("my changes come along and files that both changed are named", () => {
    const moved = moveDraft(
      draftOf({
        [PAGE]: { text: "mine" },
        "src/only-me.ts": { text: "x" },
        "src/a.ts": { text: "a" },
        "public/logo.png": null,
      }),
      to,
    );
    expect(moved).toEqual({
      base: "14",
      state: "after",
      changes: { [PAGE]: { text: "mine" }, "src/only-me.ts": { text: "x" } },
      textBefore: { [PAGE]: "<h1>Theirs</h1>", "src/only-me.ts": null },
      changedOnBothSides: [PAGE],
    });
    expect(moved && moveDraft(moved, to)?.changedOnBothSides).toEqual([PAGE]);
  });

  test("deleting a file they changed is named too", () => {
    const path = "src/components/Card.astro";
    expect(moveDraft(draftOf({ [path]: null }), to)?.changedOnBothSides).toEqual([path]);
  });

  test("their change is seen although the files were read again after it", () => {
    const draft = redraft(theirs, draftOf({ [PAGE]: { text: "mine" } }), {
      [PAGE]: { text: "me" },
    });
    expect(draft && moveDraft(draft, to)?.changedOnBothSides).toEqual([PAGE]);
  });

  test("another picture of the same size is a change", () => {
    const logo = (digest: string) => [file("public/logo.png", null, { digest })];
    const mine = { "public/logo.png": { base64: btoa("mine") } };
    const empty = { base: "12", state: "", changes: {}, textBefore: {}, changedOnBothSides: [] };
    const draft = redraft(logo("one"), empty, mine);
    const both = (digest: string) =>
      draft && moveDraft(draft, { ...to, items: logo(digest) })?.changedOnBothSides;
    expect([both("one"), both("two")]).toEqual([[], ["public/logo.png"]]);
  });

  test("nothing is left when they did the same", () => {
    expect(moveDraft(draftOf({ [PAGE]: { text: "<h1>Theirs</h1>" } }), to)).toBeUndefined();
  });

  test("a version contains the live one when it was made from it", () => {
    const versions = [
      { id: "4", parent_id: "3" },
      { id: "3", parent_id: "1" },
      { id: "2", parent_id: "1" },
      { id: "1", parent_id: null },
    ];
    expect(["1", "3", "4", "2"].map((live) => containsLive(versions, live, "4"))).toEqual([
      true,
      true,
      true,
      false,
    ]);
  });
});

test("the tree shows folders first and only what is open", () => {
  const files = currentFiles(saved, { [PAGE]: { text: "x" } });
  const rows = (...open: string[]) =>
    treeRows(files, new Set(open)).map((r) => `${r.level} ${r.path}${r.holdsChanges ? " *" : ""}`);
  expect(rows()).toEqual(["1 public/", "1 src/ *", "1 package.json"]);
  expect(rows(...foldersOf(PAGE))).toEqual([
    "1 public/",
    "1 src/",
    "2 src/components/",
    "2 src/pages/",
    `3 ${PAGE}`,
    "1 package.json",
  ]);
});

test("the search reads names and texts, unsaved ones too", () => {
  const files = currentFiles(saved, { "src/new.ts": { text: "one\n  THERE" } });
  expect(searchFiles(files, "there")).toEqual([
    { path: "src/new.ts", line: 2, column: 3, text: "  THERE" },
    { path: PAGE, line: 2, column: 4, text: "<p>there</p>" },
  ]);
  expect(searchFiles(files, "card")[0]).toMatchObject({
    path: "src/components/Card.astro",
    line: 0,
  });
  expect(searchFiles(files, "")).toEqual([]);
});

test("a version from before the components takes no new one", () => {
  const drawer = "src/sections/component.astro";
  const older = currentFiles([...saved, file("src/sections/hero.astro")], {});
  const newer = currentFiles([...saved, file(drawer)], {});
  expect([showsComponents(older), showsComponents(newer)]).toEqual([false, true]);
});

test("names become paths the theme allows", () => {
  expect(slug("Můj obrázek (1).PNG")).toBe("muj-obrazek-1.png");
  expect(componentKey("Naše 3 výhody!")).toBe("nase-3-vyhody");
  expect(componentKey("3D pohled")).toBe("d-pohled");
  expect(componentKey("!!!")).toBeUndefined();
  expect(componentKey("a".repeat(60))).toHaveLength(40);
  const files = newComponent("Výhody", "vyhody");
  expect(Object.keys(files)).toEqual([
    "src/sections/custom/vyhody.astro",
    "src/sections/custom/vyhody.json",
  ]);
  const [drawn, schema] = Object.values(files).map((f) => (f && "text" in f ? f.text : ""));
  expect(drawn).toContain('ComponentProps<"vyhody">');
  const component = parseComponent("vyhody", JSON.parse(schema ?? ""));
  expect(component.name).toEqual({ en: "Výhody" });
  for (const { id } of component.settings) expect(drawn).toContain(`settings.${id}`);
});
