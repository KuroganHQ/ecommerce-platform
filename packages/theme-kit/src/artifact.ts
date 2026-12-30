import { createHash } from "node:crypto";
import { lstat, mkdir, readdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { type Component, readComponents } from "./components.ts";
import { isPlatformPath } from "./platform-routes.ts";
import { type ThemeTokens, validateTokens } from "./tokens.ts";

/**
 * Runtime contract (spec A22): the platform, not the theme, decides the workerd compatibility
 * date and flags. Themes cannot change them (their wrangler config is ignored).
 * Bump together with the pinned workerd/miniflare versions after re-running the WP2 checks.
 */
export const RUNTIME = {
  compatibility_date: "2026-09-21",
  compatibility_flags: [] as string[],
} as const;

export type ArtifactKind = "theme" | "checkout";

export interface AssetEntry {
  sha256: string;
  size: number;
}

/** `manifest.json` at the root of an unpacked artifact directory `<root>/<id>/`. */
export interface ArtifactManifest {
  schema: 1;
  /** Content address: sha256 over every file path + content hash. Immutable. */
  id: string;
  kind: ArtifactKind;
  runtime: {
    compatibility_date: string;
    compatibility_flags: string[];
    /** Entry module, relative to `server/`. Always the first module. */
    main: string;
    /** Every module workerd may load, relative to `server/`. Nothing else is loadable. */
    modules: string[];
  };
  /** URL path (e.g. `/_astro/app.X1.js`, `/favicon.svg`) → file under `client/`. */
  assets: Record<string, AssetEntry>;
  /** Design tokens (theme.tokens.json, spec A6), used by the checkout origin. */
  tokens: ThemeTokens | null;
  /**
   * Home page section types the theme renders: the file names of its `src/sections/`. Absent on
   * a theme without that folder and on checkouts.
   */
  sections?: string[];
  /** Settings of the theme's own components, by key. Absent on a theme without any. */
  components?: Component[];
  /** CSP hashes of the only inline code allowed: Astro's island bootstrap (spec A26). */
  csp: { script_hashes: string[]; style_hashes: string[] };
}

// Adapter/Cloudflare control files that must never be served as assets.
const CLIENT_IGNORE = new Set(["_headers", "_redirects", "_routes.json", ".assetsignore"]);
const MAX_ARTIFACT_BYTES = 50 * 1024 * 1024; // spec A6: expanded size ≤ 50 MB

const cspHash = (text: string) => `sha256-${createHash("sha256").update(text).digest("base64")}`;

/**
 * Astro inlines its island bootstrap (`<script>` per client directive + the `astro-island`
 * element, one `<style>`). The strings ship prebuilt with the pinned Astro version, and themes
 * cannot register custom directives (astro.config is platform-owned), so hashing them here
 * covers every inline script a theme can legitimately emit.
 */
export async function astroInlineHashes(projectDir: string) {
  const require = createRequire(path.join(path.resolve(projectDir), "package.json"));
  const load = async (spec: string) =>
    (await import(pathToFileURL(require.resolve(spec)).href)) as Record<string, unknown>;
  const scripts: string[] = [];
  for (const d of ["idle", "load", "visible", "media", "only"]) {
    scripts.push(String((await load(`astro/runtime/client/${d}.prebuilt.js`)).default));
  }
  scripts.push(String((await load("astro/runtime/server/astro-island.prebuilt.js")).default));
  // @astrojs/solid-js adds Solid's event-replay bootstrap once per page.
  const solid = (await load("solid-js/web")) as { generateHydrationScript: () => string };
  const hy = /<script[^>]*>([\s\S]*?)<\/script>/.exec(solid.generateHydrationScript())?.[1];
  if (!hy) throw new Error("artifact: cannot extract Solid's hydration script");
  scripts.push(hy);
  const styles = [
    String((await load("astro/runtime/server/astro-island-styles.js")).ISLAND_STYLES),
  ];
  return { script_hashes: scripts.map(cspHash), style_hashes: styles.map(cspHash) };
}

export const sha256 = (data: string | Uint8Array) =>
  createHash("sha256").update(data).digest("hex");

/**
 * The content address of an artifact: sha256 over every server module and client asset
 * (path + content hash, in that order, each sorted), the tokens, the CSP hashes, the platform
 * runtime, the kind, the section types and the components. `packArtifact` assigns it; the edge
 * recomputes it after downloading an artifact, so a tampered or incomplete download can never run.
 */
export function artifactId(input: {
  kind: ArtifactKind;
  /** `[path under server/, sha256]` */
  server: [string, string][];
  /** URL path → entry, as in the manifest. */
  assets: Record<string, AssetEntry>;
  tokens: ThemeTokens | null;
  csp: ArtifactManifest["csp"];
  sections?: string[];
  components?: Component[];
}): string {
  const digest = createHash("sha256");
  for (const [f, h] of [...input.server].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)))
    digest.update(`server/${f}\0${h}\n`);
  for (const p of Object.keys(input.assets).sort())
    digest.update(`client${p}\0${input.assets[p]?.sha256}\n`);
  digest.update(`tokens\0${JSON.stringify(input.tokens)}\ncsp\0${JSON.stringify(input.csp)}\n`);
  digest.update(`runtime\0${JSON.stringify(RUNTIME)}\nkind\0${input.kind}\n`);
  if (input.sections) digest.update(`sections\0${JSON.stringify(input.sections)}\n`);
  if (input.components) digest.update(`components\0${JSON.stringify(input.components)}\n`);
  return digest.digest("hex").slice(0, 32);
}

/** Lists regular files under `dir` (relative, posix). Rejects symlinks and special files. */
async function listFiles(dir: string, rel = ""): Promise<string[]> {
  const out: string[] = [];
  for (const entry of await readdir(path.join(dir, rel), { withFileTypes: true })) {
    const relPath = rel ? `${rel}/${entry.name}` : entry.name;
    if (entry.isDirectory()) out.push(...(await listFiles(dir, relPath)));
    else if (entry.isFile()) out.push(relPath);
    else throw new Error(`artifact: unsupported file type (symlink?): ${relPath}`);
  }
  return out.sort();
}

async function sectionTypes(projectDir: string): Promise<string[] | undefined> {
  const entries = await readdir(path.join(projectDir, "src/sections"), {
    withFileTypes: true,
  }).catch((err: NodeJS.ErrnoException) => {
    if (err.code === "ENOENT") return null;
    throw err;
  });
  return entries
    ?.flatMap((e) => (e.isFile() && /^([a-z][a-z_]{0,63})\.astro$/.exec(e.name)?.[1]) || [])
    .sort();
}

async function componentsOf(projectDir: string): Promise<Component[] | undefined> {
  const { components, problems } = await readComponents(projectDir);
  const [first] = problems;
  if (first) throw new Error(`artifact: ${first.file}: ${first.message}`);
  return components.length ? components : undefined;
}

/**
 * Packs an Astro Cloudflare build (`dist/server` + `dist/client`) into an immutable,
 * content-addressed artifact directory `<outRoot>/<id>/`. Returns the manifest.
 */
export async function packArtifact(opts: {
  dist: string;
  outRoot: string;
  kind: ArtifactKind;
  tokensFile?: string;
  /** Project that produced `dist` (its Astro and its sections). Defaults to `dist/..`. */
  projectDir?: string;
}): Promise<ArtifactManifest> {
  const serverDir = path.join(opts.dist, "server");
  const clientDir = path.join(opts.dist, "client");
  // listFiles() refuses symlinked entries; the roots must be real directories too, or a build
  // could point dist/client at any readable directory and publish its files.
  for (const dir of [opts.dist, serverDir, clientDir]) {
    const st = await lstat(dir);
    if (!st.isDirectory())
      throw new Error(`artifact: ${dir} must be a real directory (no symlinks)`);
  }

  const serverFiles = (await listFiles(serverDir)).filter((f) => /\.(m?js)$/.test(f));
  if (!serverFiles.includes("entry.mjs"))
    throw new Error("artifact: dist/server/entry.mjs missing");
  const clientFiles = (await listFiles(clientDir)).filter((f) => !CLIENT_IGNORE.has(f));
  await refuseOtherRuntimeDate(path.join(serverDir, "wrangler.json"));

  let total = 0;
  // Read each file once and publish exactly the bytes that were hashed (no re-read races).
  const contents = new Map<string, Buffer>();
  const hashFile = async (abs: string, label: string) => {
    const buf = await readFile(abs);
    total += buf.byteLength;
    if (total > MAX_ARTIFACT_BYTES) throw new Error("artifact: larger than 50 MB");
    contents.set(label, buf);
    return { sha256: sha256(buf), size: buf.byteLength };
  };

  const serverHashes: [string, string][] = [];
  for (const f of serverFiles)
    serverHashes.push([f, (await hashFile(path.join(serverDir, f), `server/${f}`)).sha256]);
  const assets: Record<string, AssetEntry> = {};
  for (const f of clientFiles)
    assets[`/${f}`] = await hashFile(path.join(clientDir, f), `client/${f}`);

  refuseReservedAssets(opts.kind, assets);
  refuseUnprefixedCheckout(
    opts.kind,
    assets,
    [...contents].filter(([label]) => label.startsWith("server/")),
  );

  const tokens = opts.tokensFile
    ? validateTokens(JSON.parse(await readFile(opts.tokensFile, "utf8")))
    : null;
  const projectDir = opts.projectDir ?? path.dirname(path.resolve(opts.dist));
  const csp = await astroInlineHashes(projectDir);
  const sections = opts.kind === "theme" ? await sectionTypes(projectDir) : undefined;
  const components = opts.kind === "theme" ? await componentsOf(projectDir) : undefined;
  const id = artifactId({
    kind: opts.kind,
    server: serverHashes,
    assets,
    tokens,
    csp,
    sections,
    components,
  });

  const manifest: ArtifactManifest = {
    schema: 1,
    id,
    kind: opts.kind,
    runtime: {
      ...RUNTIME,
      compatibility_flags: [...RUNTIME.compatibility_flags],
      main: "entry.mjs",
      modules: ["entry.mjs", ...serverFiles.filter((f) => f !== "entry.mjs")],
    },
    assets,
    tokens,
    sections,
    components,
    csp,
  };

  const finalDir = path.join(opts.outRoot, id);
  if (await exists(finalDir)) return manifest; // content-addressed: identical build, nothing to do
  const tmp = path.join(opts.outRoot, `.tmp-${id}-${process.pid}`);
  await rm(tmp, { recursive: true, force: true });
  for (const [label, buf] of contents) {
    await mkdir(path.dirname(path.join(tmp, label)), { recursive: true });
    await writeFile(path.join(tmp, label), buf);
  }
  await writeFile(path.join(tmp, "manifest.json"), `${JSON.stringify(manifest, null, 2)}\n`);
  await rename(tmp, finalDir); // atomic publish of the directory
  return manifest;
}

async function exists(p: string) {
  try {
    await lstat(p);
    return true;
  } catch {
    return false;
  }
}

async function refuseOtherRuntimeDate(file: string) {
  if (!(await exists(file))) return;
  const built = JSON.parse(await readFile(file, "utf8")).compatibility_date;
  if (built !== RUNTIME.compatibility_date)
    throw new Error(
      `artifact: built for runtime date ${built}, the edge serves with ${RUNTIME.compatibility_date}`,
    );
}

const ID_RE = /^[0-9a-f]{32}$/;

function refuseReservedAssets(kind: ArtifactKind, assets: Record<string, AssetEntry>) {
  if (kind !== "theme") return;
  const reserved = Object.keys(assets).find(isPlatformPath);
  if (reserved) throw new Error(`artifact: theme file at reserved platform path ${reserved}`);
}

const CHECKOUT_ASSET_RE = /^\/_checkout\/([0-9a-f]{16})\//;

function refuseUnprefixedCheckout(
  kind: ArtifactKind,
  assets: Record<string, AssetEntry>,
  modules: [string, Buffer][],
) {
  if (kind !== "checkout") return;
  const ids = new Set<string>();
  for (const p of Object.keys(assets)) {
    const id = CHECKOUT_ASSET_RE.exec(p)?.[1];
    if (!id) throw new Error(`artifact: checkout asset outside /_checkout/<build id>/: ${p}`);
    ids.add(id);
  }
  if (ids.size > 1)
    throw new Error(
      `artifact: checkout assets under more than one build id: ${[...ids].join(", ")}`,
    );
  const legacy = modules.find(([, body]) => body.includes("/_astro/"));
  if (legacy) throw new Error(`artifact: checkout server module ${legacy[0]} references /_astro/`);
}

/**
 * Checks what the content address does not cover: the manifest's runtime section must be the
 * platform's (A22). The id covers every module and asset, the tokens, the CSP hashes and the
 * kind; the entry point, compatibility date and flags are fixed by the platform, so a
 * manifest that names anything else is refused instead of trusted.
 */
export function validateManifest(m: ArtifactManifest, id: string): ArtifactManifest {
  if (m.schema !== 1 || m.id !== id) throw new Error(`artifact ${id}: manifest mismatch`);
  if (m.kind !== "theme" && m.kind !== "checkout")
    throw new Error(`artifact ${id}: unknown kind ${JSON.stringify(m.kind)}`);
  const r = m.runtime;
  const flags = JSON.stringify(r?.compatibility_flags);
  if (
    r?.compatibility_date !== RUNTIME.compatibility_date ||
    flags !== JSON.stringify(RUNTIME.compatibility_flags) ||
    r.main !== "entry.mjs" ||
    !Array.isArray(r.modules) ||
    r.modules[0] !== "entry.mjs" ||
    new Set(r.modules).size !== r.modules.length
  )
    throw new Error(`artifact ${id}: runtime section differs from the platform runtime`);
  for (const mod of r.modules) {
    if (typeof mod !== "string" || mod.startsWith("/") || mod.split("/").includes("..")) {
      throw new Error(`artifact ${id}: bad module path ${mod}`);
    }
  }
  return m;
}

/**
 * Verifies an unpacked artifact directory before it is published: the manifest is valid,
 * every listed module and asset is present with the listed bytes, nothing else is there, and
 * the content address recomputed from the files equals the id.
 */
export async function verifyArtifact(root: string, id: string): Promise<ArtifactManifest> {
  const m = await parseManifest(root, id);
  refuseReservedAssets(m.kind, m.assets);
  const dir = path.join(root, id);
  const present = new Set(await listFiles(dir));
  const expected = new Set(["manifest.json"]);
  const server: [string, string][] = [];
  const modules: [string, Buffer][] = [];
  for (const mod of m.runtime.modules) {
    expected.add(`server/${mod}`);
    const body = await readFile(path.join(dir, "server", mod));
    server.push([mod, sha256(body)]);
    modules.push([`server/${mod}`, body]);
  }
  refuseUnprefixedCheckout(m.kind, m.assets, modules);
  for (const [p, entry] of Object.entries(m.assets)) {
    expected.add(`client${p}`);
    const body = await readFile(path.join(dir, "client", p));
    if (sha256(body) !== entry.sha256 || body.byteLength !== entry.size)
      throw new Error(`artifact ${id}: ${p} does not match the manifest`);
  }
  const extra = [...present].filter((f) => !expected.has(f));
  const missing = [...expected].filter((f) => !present.has(f));
  if (extra.length || missing.length)
    throw new Error(`artifact ${id}: extra ${extra.join(", ")} / missing ${missing.join(", ")}`);
  const computed = artifactId({
    kind: m.kind,
    server,
    assets: m.assets,
    tokens: m.tokens,
    csp: m.csp,
    sections: m.sections,
    components: m.components,
  });
  if (computed !== id) throw new Error(`artifact ${id}: content address mismatch (${computed})`);
  return m;
}

async function parseManifest(root: string, id: string): Promise<ArtifactManifest> {
  if (!ID_RE.test(id)) throw new Error(`artifact: invalid id ${JSON.stringify(id)}`);
  const m = JSON.parse(
    await readFile(path.join(root, id, "manifest.json"), "utf8"),
  ) as ArtifactManifest;
  return validateManifest(m, id);
}

/**
 * Reads and validates `<root>/<id>/manifest.json`. The id must be a content address. A theme
 * packed before a path was reserved still loads, without its files at reserved paths;
 * `onDropped` gets their count.
 */
export async function readManifest(
  root: string,
  id: string,
  onDropped?: (count: number) => void,
): Promise<ArtifactManifest> {
  const m = await parseManifest(root, id);
  if (m.kind !== "theme") return m;
  const assets = Object.fromEntries(Object.entries(m.assets).filter(([p]) => !isPlatformPath(p)));
  const count = Object.keys(m.assets).length - Object.keys(assets).length;
  if (count === 0) return m;
  onDropped?.(count);
  return { ...m, assets };
}
