import { readFileSync } from "node:fs";
import path from "node:path";

const ROOT = path.join(import.meta.dirname, "../../..");

/** Files of the platform the docs are made from. The Dockerfile copies the same ones. */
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
  archive: "crates/commerce/src/themes/archive.rs",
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
const [repeatHours] = find(FILES.requests, /visible ASCII characters; kept for (\d+) hours/);

export const limits: Record<string, string> = {
  "keys.active": String(whole(FILES.keys, "MAX_ACTIVE")),
  "keys.perSecond": String(perSecond),
  "keys.burst": String(burst),
  "requests.body": megabytes(whole(FILES.server, "BODY_LIMIT_BYTES")),
  "requests.repeatHours": String(repeatHours),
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

/** Every error that the shared parts of a request with a key can answer, with its status. */
export function errors(): Map<string, number> {
  const all = new Map([
    ["not_found", 404],
    ["method_not_allowed", 405],
    ["payload_too_large", 413],
    ["internal_error", 500],
    ["service_unavailable", 503],
  ]);
  for (const code of all.keys()) find(FILES.errors, new RegExp(`=> "(${code})"`));
  const shared = [FILES.auth, FILES.requests, FILES.repeats, FILES.rates].map(source).join("\n");
  for (const [, kind = "", code = ""] of shared.matchAll(/Error::(\w+) \{\s*code: "(\w+)"/g))
    all.set(code, STATUS[kind] ?? 500);
  return all;
}
