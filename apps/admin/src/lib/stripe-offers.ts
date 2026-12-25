import type { Schemas } from "./api.ts";

const reportedAs = {
  card: "card_payments",
  apple_pay: "card_payments",
  google_pay: "card_payments",
  blik: "blik_payments",
  p24: "p24_payments",
};
type Way = keyof typeof reportedAs;
const ways = Object.keys(reportedAs) as Way[];
const offers = ["offered", "waiting", "off", "unfinished", "unknown"] as const;
type Offer = (typeof offers)[number];

export const nothingKnown: [Offer, Way[]][] = [["unknown", ways]];

export function stripeOffers(
  account: Pick<Schemas["StripeAccount"], "ready" | "capabilities">,
): [Offer, Way[]][] {
  const offer = (way: Way): Offer => {
    const said = account.capabilities[reportedAs[way]] ?? "inactive";
    if (!account.ready) return said === "pending" ? "waiting" : "unfinished";
    if (!Object.keys(account.capabilities).length) return "unknown";
    if (said === "active") return "offered";
    if (said === "pending") return "waiting";
    return said === "inactive" ? "off" : "unknown";
  };
  return offers
    .map((o): [Offer, Way[]] => [o, ways.filter((way) => offer(way) === o)])
    .filter(([, found]) => found.length > 0);
}
