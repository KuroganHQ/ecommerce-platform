import { createVerify, randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import type { Context, Hono } from "hono";

/** Google Search Console and Google's token endpoint, as documented:
 * https://developers.google.com/webmaster-tools/v1/api_reference_index
 * https://developers.google.com/identity/protocols/oauth2/service-account */
export const ACCOUNT = "search-console@platform.example";
const PUBLIC_KEY = readFileSync(
  new URL("../../../fixtures/search-console/test-key.pub.pem", import.meta.url),
);
const SCOPE = "https://www.googleapis.com/auth/webmasters.readonly";
const LEVELS = ["siteOwner", "siteFullUser", "siteRestrictedUser", "siteUnverifiedUser"];
const DAY_MS = 86_400_000;
const PACIFIC_MS = 8 * 3_600_000;
const FIRST_UNFINISHED_DAYS_AGO = 2;

interface Row {
  page: string;
  query: string;
  clicks: number;
  impressions: number;
  position: number;
}
interface Site {
  permission: string;
  rows: Row[];
  days: number;
  refuse?: { status: number; reason: string; retryAfter?: number; times: number };
}

const sites = new Map<string, Site>();
const tokens = new Map<string, number>();

const day = (ago: number) =>
  new Date(Date.now() - PACIFIC_MS - ago * DAY_MS).toISOString().slice(0, 10);

function refusal(c: Context, status: number, reason: string, message: string) {
  return c.json(
    { error: { errors: [{ domain: "global", reason, message }], code: status, message } },
    status as 403,
  );
}

function claimsOf(assertion: string): Record<string, unknown> | null {
  const [header = "", claims = "", signature = ""] = assertion.split(".");
  try {
    const json = (part: string) => JSON.parse(Buffer.from(part, "base64url").toString());
    if (json(header).alg !== "RS256") return null;
    const signed = createVerify("RSA-SHA256").update(`${header}.${claims}`);
    return signed.verify(PUBLIC_KEY, signature, "base64url") ? json(claims) : null;
  } catch {
    return null;
  }
}

const isRow = (r: unknown): r is Row => {
  const row = (r ?? {}) as Partial<Row>;
  return (
    typeof row.page === "string" &&
    typeof row.query === "string" &&
    [row.clicks, row.impressions, row.position].every((n) => typeof n === "number")
  );
};

export function searchConsoleRoutes(app: Hono) {
  app.post("/google/token", async (c) => {
    const form = await c.req.parseBody();
    const refused = (error: string, error_description: string) =>
      c.json({ error, error_description }, 400);
    if (form.grant_type !== "urn:ietf:params:oauth:grant-type:jwt-bearer")
      return refused("unsupported_grant_type", "Invalid grant_type");
    const claims = claimsOf(String(form.assertion ?? ""));
    if (!claims) return refused("invalid_grant", "Invalid JWT Signature.");
    if (claims.iss !== ACCOUNT) return refused("invalid_grant", "Invalid grant: account not found");
    if (claims.scope !== SCOPE) return refused("invalid_scope", "Invalid OAuth scope.");
    const [from, to] = [Number(claims.iat), Number(claims.exp)];
    const now = Date.now() / 1000;
    if (!(to > now && from <= now + 60 && to - from <= 3600))
      return refused("invalid_grant", "Invalid JWT: Token must be a short-lived token");
    const access_token = randomUUID();
    tokens.set(access_token, Date.now() + 3_599_000);
    return c.json({ access_token, expires_in: 3599, token_type: "Bearer" });
  });

  const known = (c: Context) => {
    const token = c.req.header("authorization")?.replace(/^Bearer /, "") ?? "";
    return (tokens.get(token) ?? 0) > Date.now();
  };

  app.get("/google/webmasters/v3/sites", (c) => {
    if (!known(c)) return refusal(c, 401, "authError", "Invalid Credentials");
    const siteEntry = [...sites].map(([siteUrl, s]) => ({
      siteUrl,
      permissionLevel: s.permission,
    }));
    return c.json({ siteEntry });
  });

  app.get("/google/webmasters/v3/sites/:site", (c) => {
    if (!known(c)) return refusal(c, 401, "authError", "Invalid Credentials");
    const siteUrl = c.req.param("site");
    const site = sites.get(siteUrl);
    if (!site)
      return refusal(
        c,
        403,
        "forbidden",
        `User does not have sufficient permission for site '${siteUrl}'.`,
      );
    return c.json({ siteUrl, permissionLevel: site.permission });
  });

  app.post("/google/webmasters/v3/sites/:site/searchAnalytics/query", async (c) => {
    if (!known(c)) return refusal(c, 401, "authError", "Invalid Credentials");
    const siteUrl = c.req.param("site");
    const site = sites.get(siteUrl);
    if (!site || site.permission === "siteUnverifiedUser")
      return refusal(
        c,
        403,
        "forbidden",
        `User does not have sufficient permission for site '${siteUrl}'.`,
      );
    if (site.refuse && site.refuse.times > 0) {
      site.refuse.times -= 1;
      if (site.refuse.retryAfter) c.header("retry-after", String(site.refuse.retryAfter));
      return refusal(c, site.refuse.status, site.refuse.reason, "Quota exceeded.");
    }
    const body = await c.req.json().catch(() => ({}));
    const { startDate, endDate, rowLimit = 1000, startRow = 0, dataState = "final" } = body;
    const dates = [startDate, endDate];
    if (!dates.every((d) => /^\d{4}-\d{2}-\d{2}$/.test(d)) || startDate > endDate)
      return refusal(c, 400, "invalidParameter", "Invalid date range");
    if (!(rowLimit >= 1 && rowLimit <= 25_000 && startRow >= 0))
      return refusal(c, 400, "invalidParameter", "Invalid rowLimit or startRow");
    const dimensions: string[] = body.dimensions ?? [];
    if (!dimensions.every((d) => ["date", "page", "query"].includes(d)))
      return refusal(c, 400, "invalidParameter", "Invalid dimension");

    const filters: { dimension: string; operator?: string; expression: string }[] = (
      body.dimensionFilterGroups ?? []
    ).flatMap((g: { filters?: unknown[] }) => g.filters ?? []);
    const passes = (row: Row) =>
      filters.every((f) => {
        const value = f.dimension === "page" ? row.page : row.query;
        return f.operator === "includingRegex"
          ? new RegExp(f.expression).test(value)
          : value === f.expression;
      });
    const finished = Array.from({ length: site.days }, (_, i) =>
      day(FIRST_UNFINISHED_DAYS_AGO + 1 + i),
    ).filter((d) => d >= startDate && d <= endDate);

    const sums = new Map<string, { keys: string[]; clicks: number; shown: number; at: number }>();
    for (const date of finished)
      for (const row of site.rows.filter(passes)) {
        const keys = dimensions.map((d) =>
          d === "date" ? date : d === "page" ? row.page : row.query,
        );
        const sum = sums.get(keys.join("\n")) ?? { keys, clicks: 0, shown: 0, at: 0 };
        sum.clicks += row.clicks;
        sum.shown += row.impressions;
        sum.at += row.impressions * row.position;
        sums.set(keys.join("\n"), sum);
      }
    const rows = [...sums.values()]
      .sort((a, b) => (dimensions.includes("date") ? 0 : b.clicks - a.clicks))
      .slice(startRow, startRow + rowLimit)
      .map((s) => ({
        keys: s.keys,
        clicks: s.clicks,
        impressions: s.shown,
        ctr: s.shown ? s.clicks / s.shown : 0,
        position: s.shown ? s.at / s.shown : 0,
      }));
    const unfinished = day(FIRST_UNFINISHED_DAYS_AGO);
    const metadata =
      dataState === "all" && dimensions.includes("date") && endDate >= unfinished
        ? { first_incomplete_date: unfinished }
        : undefined;
    return c.json({ rows, responseAggregationType: "byPage", metadata });
  });

  app.put("/google/test/sites/:site", async (c) => {
    const body = await c.req.json().catch(() => null);
    const { permission = "siteRestrictedUser", rows = [], days = 90, refuse } = body ?? {};
    if (!body || !LEVELS.includes(permission) || !Array.isArray(rows) || !rows.every(isRow))
      return c.json({ error: "expected {permission?, rows?, days?, refuse?}" }, 400);
    sites.set(c.req.param("site"), { permission, rows, days, refuse });
    return c.body(null, 204);
  });
  app.delete("/google/test/sites/:site", (c) => {
    sites.delete(c.req.param("site"));
    return c.body(null, 204);
  });
}
