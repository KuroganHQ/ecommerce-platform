import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import * as components from "../../../packages/theme-kit/src/components.ts";
import { RULES } from "../../../packages/theme-kit/src/lint.ts";

const ROOT = path.join(import.meta.dirname, "../../..");

export const source = (file: string) => readFileSync(path.join(ROOT, file), "utf8");

const FILES = {
  keys: "crates/commerce/src/api_keys.rs",
  webhooks: "crates/commerce/src/webhooks.rs",
  auth: "crates/api/src/auth.rs",
  errors: "crates/platform/src/error.rs",
  requests: "crates/api/src/admin.rs",
  repeats: "crates/commerce/src/idempotency.rs",
  rates: "crates/api/src/rate_limit.rs",
  server: "crates/api/src/lib.rs",
  pictures: "crates/commerce/src/media/encode.rs",
  points: "crates/commerce/src/pickup_points.rs",
  collections: "crates/commerce/src/recommendations/collections.rs",
  versions: "crates/commerce/src/themes/revisions.rs",
  archive: "crates/commerce/src/themes/archive.rs",
  code: "crates/commerce/src/themes/code.rs",
  files: "crates/commerce/src/themes/files.rs",
  settings: "crates/commerce/src/components/settings.rs",
  sections: "crates/commerce/src/home/sections.rs",
  apps: "crates/commerce/src/apps/mod.rs",
  installs: "crates/commerce/src/apps/installs.rs",
  storefront: "openapi.storefront.json",
  tsconfig: "themes/conversion/tsconfig.json",
} as const;

function find(file: string, pattern: RegExp): string[] {
  const found = pattern.exec(source(file));
  if (!found) throw new Error(`${file} no longer matches ${pattern}: update apps/docs/scripts`);
  return found.slice(1);
}

function whole(file: string, name: string): number {
  const [value = ""] = find(file, new RegExp(`const ${name}: \\w+ = ([\\d_ *]+);`));
  return value
    .replaceAll("_", "")
    .split("*")
    .reduce((all, n) => all * Number(n), 1);
}

const megabytes = (bytes: number) => `${bytes / 1024 / 1024} MB`;

const [perSecond, burst] = find(
  FILES.rates,
  /fn api_keys\(\) -> Self \{\s*Self::new\((\d+), (\d+)\)/,
);
const [windowHours] = find(
  FILES.webhooks,
  /RETRY_WINDOW: Duration = Duration::from_secs\((\d+) \* 3600\)/,
);
const [firstRetry, longestRetry] = find(
  FILES.webhooks,
  /fn retry_delay[^}]*?from_secs\((\d+)\)[^}]*?from_secs\((\d+) \* 3600\)/,
);
const [webhookTimeout] = find(
  FILES.webhooks,
  /RESPONSE_LIMITS[^;]*?timeout: Duration::from_secs\((\d+)\)/,
);
const PURGE = /FUNCTION platform\.purge_idempotency_keys\(\) RETURNS[^;]*?interval '(\d+) hours'/;
const purges = readdirSync(path.join(ROOT, "migrations"))
  .sort()
  .map((name) => `migrations/${name}`)
  .filter((file) => /FUNCTION platform\.purge_idempotency_keys\(\) RETURNS/.test(source(file)));
const [repeatHours] = find(purges.at(-1) ?? "migrations", PURGE);

const [limitCode = ""] = find(
  FILES.server,
  /pub fn body_limit\(path: &str\) -> usize \{(.*?)\n\}/s,
);
const prefixes = new Map(
  [...limitCode.matchAll(/let (\w+) = path\.strip_prefix\("([^"]+)"\)/g)].map(
    ([, name = "", prefix = ""]) => [name, prefix],
  ),
);

export function bodyLimit(path: string): string {
  for (const [, condition = "", size = ""] of limitCode.matchAll(/if (.*?)\s*\{\s*(.*?)\s*\}/gs)) {
    const prefix = prefixes.get(/^\w+/.exec(condition)?.[0] ?? "") ?? "";
    const tests = [...condition.matchAll(/(?: == |\.(ends_with|contains)\()"([^"]+)"/g)];
    if (tests.length === 0)
      throw new Error(`scripts/facts.ts cannot read body_limit: ${condition}`);
    const rest = path.startsWith(prefix) ? path.slice(prefix.length) : undefined;
    const applies = tests.some(([, how, text = ""]) =>
      how === "ends_with"
        ? rest?.endsWith(text)
        : how === "contains"
          ? rest?.includes(text)
          : rest === text,
    );
    if (!applies) continue;
    const [, module = "", name = ""] = /^commerce::([\w:]+)::(\w+)/.exec(size) ?? [];
    return megabytes(whole(`crates/commerce/src/${module.replaceAll("::", "/")}.rs`, name));
  }
  return megabytes(whole(FILES.server, "BODY_LIMIT_BYTES"));
}

const [codeMinutes] = find(
  FILES.installs,
  /CODE_TTL: Duration = Duration::from_secs\((\d+) \* 60\)/,
);
const [collections] = find(FILES.collections, /FROM collections ORDER BY id DESC LIMIT (\d+)/);
const [versions] = find(FILES.versions, /ORDER BY r\.number DESC LIMIT (\d+)/);

export const limits: Record<string, string> = {
  "keys.active": String(whole(FILES.keys, "MAX_ACTIVE")),
  "keys.perSecond": String(perSecond),
  "keys.burst": String(burst),
  "requests.body": megabytes(whole(FILES.server, "BODY_LIMIT_BYTES")),
  "requests.picture": megabytes(whole(FILES.pictures, "MAX_BYTES")),
  "lists.points": String(whole(FILES.points, "SHOWN")),
  "lists.collections": String(collections),
  "lists.versions": String(versions),
  "requests.repeatHours": String(repeatHours),
  "apps.codeMinutes": String(codeMinutes),
  "apps.most": String(whole(FILES.apps, "MAX_APPS")),
  "themes.packed": megabytes(whole(FILES.archive, "MAX_UPLOAD_BYTES")),
  "themes.unpacked": megabytes(whole(FILES.archive, "MAX_EXPANDED_BYTES")),
  "themes.files": String(whole(FILES.archive, "MAX_ENTRIES")),
  "themes.textFile": `${whole(FILES.files, "MAX_TEXT_BYTES") / 1024} kB`,
  "themes.mediaFile": megabytes(whole(FILES.code, "MAX_MEDIA_BYTES")),
  "themes.save": bodyLimit("/admin/v1/themes/revisions/{id}/code"),
  "themes.builds": String(whole(FILES.versions, "MAX_PENDING_BUILDS")),
  "components.most": String(components.MAX_COMPONENTS),
  "components.settings": String(components.MAX_SETTINGS),
  "components.inItem": String(components.MAX_ITEM_SETTINGS),
  "components.file": `${components.MAX_FILE_BYTES / 1024} kB`,
  "components.lines": String(whole(FILES.settings, "MAX_LINES")),
  "components.html": String(whole(FILES.settings, "MAX_HTML")),
  "components.button": String(whole(FILES.sections, "MAX_BUTTON")),
  "webhooks.subscriptions": String(whole(FILES.webhooks, "MAX_SUBSCRIPTIONS")),
  "webhooks.windowHours": String(windowHours),
  "webhooks.firstRetry": String(firstRetry),
  "webhooks.longestRetryHours": String(longestRetry),
  "webhooks.timeout": String(webhookTimeout),
};

export const events = (): string[] =>
  [
    ...(find(FILES.webhooks, /pub const EVENTS: \[&str; \d+\] = \[([^\]]+)\]/)[0] ?? "").matchAll(
      /"([^"]+)"/g,
    ),
  ].map(([, name]) => name ?? "");

export function personalData(): { event: string; field: string }[] {
  const [listed = ""] = find(FILES.webhooks, /PERSONAL_DATA: \[[^=]*= \[(.*?)\];/s);
  return [...listed.matchAll(/"([a-z.]+)",\s*"([a-z_]+)",\s*"/g)].map(
    ([, event = "", field = ""]) => ({ event, field }),
  );
}

const STATUS: Record<string, number> = {
  BadRequest: 400,
  Unauthorized: 401,
  PaymentRequired: 402,
  Forbidden: 403,
  Conflict: 409,
  Validation: 422,
  TooManyRequests: 429,
  NotConfigured: 503,
};

export function sharedErrors(): Map<string, number[]> {
  const all = new Map([
    ["not_found", [404]],
    ["method_not_allowed", [405]],
    ["payload_too_large", [413]],
    ["internal_error", [500]],
    ["service_unavailable", [503]],
  ]);
  for (const code of all.keys()) find(FILES.errors, new RegExp(`=> "(${code})"`));
  const shared = [FILES.auth, FILES.requests, FILES.repeats, FILES.rates].map(source).join("\n");
  for (const [, kind = "", code = ""] of shared.matchAll(/Error::(\w+) \{\s*code: "(\w+)"/g)) {
    const status = STATUS[kind];
    if (!status) throw new Error(`scripts/facts.ts does not know the status of Error::${kind}`);
    all.set(code, [...new Set([...(all.get(code) ?? []), status])].sort());
  }
  return all;
}

const CHECKED_BY = ["packages/theme-kit/src", "apps/theme-builder/src"];
const NOT_A_NAME = ["string;", "r.id"];

export function ruleNames(): string[] {
  const code = CHECKED_BY.flatMap((dir) =>
    readdirSync(path.join(ROOT, dir))
      .filter((name) => name.endsWith(".ts") && !name.endsWith(".test.ts"))
      .map((name) => source(`${dir}/${name}`)),
  );
  const names = code
    .flatMap((text) => [...text.matchAll(/\brule: (.+?)(?:,| \}|$)/gm)])
    .map(([, value = ""]) => value)
    .filter((value) => !NOT_A_NAME.includes(value))
    .flatMap((value) => {
      const found = [...value.matchAll(/"([\w-]+)"/g)].map(([, name = ""]) => name);
      if (!found.length) throw new Error(`scripts/facts.ts cannot read the theme rule ${value}`);
      return found;
    });
  return [...new Set([...RULES.map((r) => r.id), ...names])];
}

interface Field {
  $ref?: string;
  type?: string;
  oneOf?: Field[];
}
const storefront: Record<string, { required?: string[]; properties?: Record<string, Field> }> =
  JSON.parse(source(FILES.storefront)).components.schemas;
const typeOf = (f: Field): string =>
  f.oneOf?.map(typeOf).join(" | ") ?? f.$ref?.split("/").at(-1) ?? f.type ?? "unknown";

export function fieldsOf(type: string): string {
  const { required = [], properties } = storefront[type] ?? {};
  if (!properties) throw new Error(`${FILES.storefront} has no ${type} with fields`);
  const names = [...new Set([...required, ...Object.keys(properties)])];
  const fields = names.map(
    (name) => `${name}${required.includes(name) ? "" : "?"}: ${typeOf(properties[name] ?? {})}`,
  );
  return `{ ${fields.join(", ")} }`;
}

export const tsconfig = source(FILES.tsconfig);

export const mediaTypes = (): string[] =>
  [
    ...(find(FILES.code, /const MEDIA: \[&str; \d+\] = \[(.*?)\];/s)[0] ?? "").matchAll(/"(\w+)"/g),
  ].map(([, type]) => type ?? "");
