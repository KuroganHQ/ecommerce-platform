import { t } from "@platform/storefront-sdk/format";
import type { ShippingOption } from "@platform/storefront-sdk/types";

export function deliveryText(
  m: Record<string, string>,
  locale: string,
  method: Pick<ShippingOption, "carrier" | "delivery">,
): string | null {
  if (!method.delivery) return null;
  const { from, to } = method.delivery;
  const oneDay = from === to;
  const day = (date: string) =>
    new Date(`${date}T12:00:00Z`)
      .toLocaleDateString(locale, {
        weekday: oneDay ? "long" : "short",
        day: "numeric",
        month: "short",
        timeZone: "UTC",
      })
      .replaceAll(" ", "\u00a0");
  const what = method.carrier === "personal_pickup" ? "ready" : "delivery";
  return t(m, `checkout.${what}_${oneDay ? "on" : "between"}`, {
    from: day(from),
    to: day(to),
  });
}
