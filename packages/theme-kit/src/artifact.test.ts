import { mkdir, mkdtemp, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "vitest";
import {
  artifactId,
  packArtifact,
  readManifest,
  validateManifest,
  verifyArtifact,
} from "./artifact.ts";

const PROJECT = fileURLToPath(new URL("../../../themes/conversion", import.meta.url));

async function dist(files: Record<string, string>) {
  const d = await mkdtemp(path.join(tmpdir(), "wp2-pack-"));
  for (const [p, body] of Object.entries(files)) {
    await mkdir(path.dirname(path.join(d, p)), { recursive: true });
    await writeFile(path.join(d, p), body);
  }
  return d;
}

test("content-addressed, idempotent, control files excluded, exact bytes published", async () => {
  const out = await mkdtemp(path.join(tmpdir(), "wp2-out-"));
  const d = await dist({
    "server/entry.mjs": "export default {}",
    "client/_astro/a.js": "1",
    "client/_headers": "x",
  });
  const a = await packArtifact({ dist: d, outRoot: out, kind: "theme", projectDir: PROJECT });
  const b = await packArtifact({ dist: d, outRoot: out, kind: "theme", projectDir: PROJECT });
  expect(a.id).toBe(b.id);
  expect(Object.keys(a.assets)).toEqual(["/_astro/a.js"]);
  expect(await readFile(path.join(out, a.id, "client/_astro/a.js"), "utf8")).toBe("1");
  expect((await readManifest(out, a.id)).runtime.modules).toEqual(["entry.mjs"]);
  await expect(readManifest(out, "../etc")).rejects.toThrow();
});

test("a theme names the home page sections it has a file for, inside its content address", async () => {
  const out = await mkdtemp(path.join(tmpdir(), "shop198-out-"));
  const d = await dist({ "server/entry.mjs": "export default {}", "client/a.js": "1" });
  const project = await dist({
    "package.json": "{}",
    "src/sections/hero.astro": "",
    "src/sections/blog.astro": "",
    "src/sections/card.ts": "",
  });
  await symlink(path.join(PROJECT, "node_modules"), path.join(project, "node_modules"));
  const pack = (kind: "theme" | "checkout") =>
    packArtifact({ dist: d, outRoot: out, kind, projectDir: project });

  const m = await pack("theme");
  expect(m.sections).toEqual(["blog", "hero"]);
  expect((await verifyArtifact(out, m.id)).sections).toEqual(["blog", "hero"]);
  const file = path.join(out, m.id, "manifest.json");
  await writeFile(file, JSON.stringify({ ...m, sections: ["blog", "hero", "products"] }));
  await expect(verifyArtifact(out, m.id)).rejects.toThrow(/content address/);

  await rm(path.join(project, "src/sections"), { recursive: true });
  const older = await pack("theme");
  expect(older.id).not.toBe(m.id);
  expect(
    JSON.parse(await readFile(path.join(out, older.id, "manifest.json"), "utf8")),
  ).not.toHaveProperty("sections");
});

test("a theme carries the settings of its components, inside its content address", async () => {
  const out = await mkdtemp(path.join(tmpdir(), "shop294-out-"));
  const d = await dist({ "server/entry.mjs": "export default {}", "client/a.js": "1" });
  const schema = (en: string) =>
    JSON.stringify({ name: { en }, category: "text", settings: [] }, null, 2);
  const project = await dist({
    "package.json": "{}",
    "src/sections/hero.astro": "",
    "src/sections/custom/logo-strip.astro": "",
    "src/sections/custom/logo-strip.json": schema("Logos"),
  });
  await symlink(path.join(PROJECT, "node_modules"), path.join(project, "node_modules"));
  const pack = () => packArtifact({ dist: d, outRoot: out, kind: "theme", projectDir: project });

  const m = await pack();
  expect(m.sections).toEqual(["hero"]);
  expect(m.components).toEqual([
    { key: "logo-strip", name: { en: "Logos" }, category: "text", settings: [] },
  ]);
  expect((await verifyArtifact(out, m.id)).components).toEqual(m.components);
  const file = path.join(out, m.id, "manifest.json");
  await writeFile(file, JSON.stringify({ ...m, components: [] }));
  await expect(verifyArtifact(out, m.id)).rejects.toThrow(/content address/);

  await writeFile(path.join(project, "src/sections/custom/logo-strip.json"), schema("Brands"));
  expect((await pack()).id).not.toBe(m.id);

  await writeFile(path.join(project, "src/sections/custom/logo-strip.json"), "{}");
  await expect(pack()).rejects.toThrow(/custom\/logo-strip.json: name/);
});

test("the id of a theme without components stays what it was before them", () => {
  const theme = {
    kind: "theme" as const,
    server: [["entry.mjs", "a"]] as [string, string][],
    assets: { "/a.js": { sha256: "b", size: 1 } },
    tokens: null,
    csp: { script_hashes: [], style_hashes: [] },
    sections: ["hero"],
  };
  expect(artifactId({ ...theme, components: undefined })).toBe("112c55c443ee4dde73031337270aaf25");
});

test("refuses symlinked roots and entries", async () => {
  const out = await mkdtemp(path.join(tmpdir(), "wp2-out-"));
  const secret = await dist({ "secret.txt": "private" });
  const d = await dist({ "server/entry.mjs": "export default {}" });
  await symlink(secret, path.join(d, "client"));
  await expect(
    packArtifact({ dist: d, outRoot: out, kind: "theme", projectDir: PROJECT }),
  ).rejects.toThrow(/real directory/);

  const e = await dist({ "server/entry.mjs": "export default {}", "client/ok.txt": "1" });
  await symlink(path.join(secret, "secret.txt"), path.join(e, "client/leak.txt"));
  await expect(
    packArtifact({ dist: e, outRoot: out, kind: "theme", projectDir: PROJECT }),
  ).rejects.toThrow(/symlink/);
});

test("verify recomputes the content address and refuses tampered, missing or extra files", async () => {
  const d = await dist({ "server/entry.mjs": "export default {}", "client/_astro/a.js": "1" });
  const pack = async () => {
    const out = await mkdtemp(path.join(tmpdir(), "wp6-verify-"));
    return {
      out,
      m: await packArtifact({ dist: d, outRoot: out, kind: "theme", projectDir: PROJECT }),
    };
  };
  const ok = await pack();
  expect((await verifyArtifact(ok.out, ok.m.id)).id).toBe(ok.m.id);

  const tampered = await pack();
  await writeFile(path.join(tampered.out, tampered.m.id, "server/entry.mjs"), "export default 1");
  await expect(verifyArtifact(tampered.out, tampered.m.id)).rejects.toThrow(/content address/);

  const extra = await pack();
  await writeFile(path.join(extra.out, extra.m.id, "server/evil.mjs"), "1");
  await expect(verifyArtifact(extra.out, extra.m.id)).rejects.toThrow(/extra server\/evil.mjs/);

  const asset = await pack();
  await writeFile(path.join(asset.out, asset.m.id, "client/_astro/a.js"), "2");
  await expect(verifyArtifact(asset.out, asset.m.id)).rejects.toThrow(/does not match/);
});

test("a theme cannot publish files at reserved platform paths", async () => {
  const out = await mkdtemp(path.join(tmpdir(), "shop115-out-"));
  for (const file of [
    "checkout",
    "checkout/index.html",
    "_checkout/b1/app.js",
    "_p/cart",
    "o/x",
    "account",
    "CHECKOUT",
    "%63heckout",
    "cs/checkout",
    "en-GB/withdraw",
  ]) {
    const d = await dist({ "server/entry.mjs": "export default {}", [`client/${file}`]: "x" });
    await expect(
      packArtifact({ dist: d, outRoot: out, kind: "theme", projectDir: PROJECT }),
      file,
    ).rejects.toThrow(/reserved platform path/);
  }
  const ok = await dist({
    "server/entry.mjs": "export default {}",
    "client/_astro/a.js": "1",
    "client/checkout.svg": "<svg/>",
    "client/p/checkout": "x",
  });
  const theme = await packArtifact({ dist: ok, outRoot: out, kind: "theme", projectDir: PROJECT });
  expect(Object.keys(theme.assets)).toEqual(["/_astro/a.js", "/checkout.svg", "/p/checkout"]);

  const platform = await dist({
    "server/entry.mjs": 'export default "/_checkout/0123456789abcdef/a.js"',
    "client/_checkout/0123456789abcdef/a.js": "1",
    "client/_checkout/0123456789abcdef/chunks/b.css": "2",
  });
  const checkout = await packArtifact({
    dist: platform,
    outRoot: out,
    kind: "checkout",
    projectDir: PROJECT,
  });
  expect(Object.keys(checkout.assets)).toEqual([
    "/_checkout/0123456789abcdef/a.js",
    "/_checkout/0123456789abcdef/chunks/b.css",
  ]);
  expect((await verifyArtifact(out, checkout.id)).id).toBe(checkout.id);
});

const NON_CONFORMING_CHECKOUTS: [string, Record<string, string>, RegExp][] = [
  [
    "/_astro/a.js",
    { "client/_astro/a.js": "1" },
    /outside \/_checkout\/<build id>\/: \/_astro\/a.js/,
  ],
  [
    "/favicon.svg",
    { "client/favicon.svg": "<svg/>" },
    /outside \/_checkout\/<build id>\/: \/favicon.svg/,
  ],
  [
    "two build ids",
    {
      "client/_checkout/0123456789abcdef/a.js": "1",
      "client/_checkout/fedcba9876543210/b.js": "2",
    },
    /more than one build id/,
  ],
  [
    "a server module referencing /_astro/",
    {
      "server/entry.mjs": 'export default "/_astro/a.js"',
      "client/_checkout/0123456789abcdef/a.js": "1",
    },
    /server module server\/entry.mjs references \/_astro\//,
  ],
];

test.each(NON_CONFORMING_CHECKOUTS)(
  "a checkout build with %s is refused",
  async (_, files, error) => {
    const d = await dist({ "server/entry.mjs": "export default {}", ...files });
    const out = await mkdtemp(path.join(tmpdir(), "shop119-out-"));
    await expect(
      packArtifact({ dist: d, outRoot: out, kind: "checkout", projectDir: PROJECT }),
    ).rejects.toThrow(error);
  },
);

test("a theme keeps /_astro/ assets, root files and /_astro/ references", async () => {
  const out = await mkdtemp(path.join(tmpdir(), "shop119-out-"));
  const d = await dist({
    "server/entry.mjs": 'export default "/_astro/a.js"',
    "client/_astro/a.js": "1",
    "client/favicon.svg": "<svg/>",
  });
  const m = await packArtifact({ dist: d, outRoot: out, kind: "theme", projectDir: PROJECT });
  expect((await verifyArtifact(out, m.id)).id).toBe(m.id);
});

test("verify refuses a checkout manifest edited to a non-conforming build", async () => {
  const out = await mkdtemp(path.join(tmpdir(), "shop119-out-"));
  const d = await dist({
    "server/entry.mjs": "export default {}",
    "client/_checkout/0123456789abcdef/a.js": "1",
  });
  const m = await packArtifact({ dist: d, outRoot: out, kind: "checkout", projectDir: PROJECT });
  const manifest = path.join(out, m.id, "manifest.json");
  const forged = (extra: string) => ({
    ...m,
    assets: { ...m.assets, [extra]: { sha256: "0".repeat(64), size: 1 } },
  });
  for (const [extra, error] of [
    ["/favicon.svg", /outside \/_checkout\/<build id>\/: \/favicon.svg/],
    ["/_astro/a.js", /outside \/_checkout\/<build id>\/: \/_astro\/a.js/],
    ["/_checkout/fedcba9876543210/b.js", /more than one build id/],
  ] as const) {
    await writeFile(manifest, JSON.stringify(forged(extra)));
    await expect(verifyArtifact(out, m.id), extra).rejects.toThrow(error);
  }
  await writeFile(manifest, JSON.stringify(m));
  await writeFile(path.join(out, m.id, "server/entry.mjs"), 'export default "/_astro/a.js"');
  await expect(verifyArtifact(out, m.id)).rejects.toThrow(/references \/_astro\//);
});

test("a theme manifest naming a reserved asset is refused on publish and loads without it", async () => {
  const out = await mkdtemp(path.join(tmpdir(), "shop115-out-"));
  const d = await dist({ "server/entry.mjs": "export default {}", "client/_astro/a.js": "1" });
  const m = await packArtifact({ dist: d, outRoot: out, kind: "theme", projectDir: PROJECT });
  const forged = {
    ...m,
    assets: { ...m.assets, "/checkout": { sha256: "0".repeat(64), size: 1 } },
  };
  await writeFile(path.join(out, m.id, "manifest.json"), JSON.stringify(forged));
  await expect(verifyArtifact(out, m.id)).rejects.toThrow(/reserved platform path \/checkout/);
  const dropped: number[] = [];
  const loaded = await readManifest(out, m.id, (n) => dropped.push(n));
  expect(Object.keys(loaded.assets)).toEqual(["/_astro/a.js"]);
  expect(dropped).toEqual([1]);
  expect(Object.keys(validateManifest({ ...forged, kind: "checkout" }, m.id).assets)).toEqual([
    "/_astro/a.js",
    "/checkout",
  ]);
});

test("refuses a build made for another runtime date than the one the edge serves with", async () => {
  const out = await mkdtemp(path.join(tmpdir(), "shop291-out-"));
  const pack = async (date: string) =>
    packArtifact({
      dist: await dist({
        "server/entry.mjs": "export default {}",
        "server/wrangler.json": JSON.stringify({ compatibility_date: date }),
        "client/a.js": "1",
      }),
      outRoot: out,
      kind: "theme",
      projectDir: PROJECT,
    });
  expect((await pack("2026-09-21")).runtime.compatibility_date).toBe("2026-09-21");
  await expect(pack("2026-12-01")).rejects.toThrow(/built for runtime date 2026-12-01/);
});
