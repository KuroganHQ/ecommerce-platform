import { t } from "../i18n/index.ts";

/** What the server stores (`last_error`), in the order the patterns have to be tried. */
const REASONS = [
  [/refused the OAuth credentials/, "keys"],
  [/^HTTP 40[13]\b/, "refused"],
  [/^HTTP 4(04|10)\b/, "unknown"],
  [/^HTTP 429\b/, "busy"],
  [/^HTTP 5/, "down"],
  [/^HTTP /, "rejected"],
  [/retry window ended/, "late"],
  [/https/, "https"],
  [/subscription is disabled/, "inactive"],
  [/not (a )?public/, "address"],
  [/^request failed|could not be reached/, "unreachable"],
  [/larger than|too large/, "long"],
  [/ is not configured$/, "incomplete"],
  [/^GA4 validation/, "invalid"],
  [/consent withdrawn/, "consent"],
  [/no identifier/, "unmatched"],
] as const;

export function failureReason(stored: string): string {
  const known = REASONS.find(([pattern]) => pattern.test(stored));
  return known ? t(`deliveries.${known[1]}`) : stored;
}

export function endpointLabel(url: string, all: readonly string[]): string {
  const { host } = new URL(url);
  const shared = all.filter((other) => new URL(other).host === host).length > 1;
  return shared ? url.replace(/^https?:\/\//, "") : host;
}
