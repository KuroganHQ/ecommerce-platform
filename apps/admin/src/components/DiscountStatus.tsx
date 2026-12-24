import { Badge } from "@platform/ui";
import { formatDate, formatDateTime, plural, t } from "../i18n/index.ts";
import { discountState, discountTone, discountWhen } from "../lib/discounts.ts";

export function DiscountStatus(props: { of: Parameters<typeof discountState>[0] }) {
  const state = () => discountState(props.of);
  const when = () => {
    const w = discountWhen(props.of);
    if (!w) return undefined;
    if (w.key === "endedOn") return t("sales.endedOn", { date: formatDate(w.date) });
    if ("date" in w) return t(`sales.${w.key}`, { date: formatDateTime(w.date) });
    const text = w.key === "endsIn" ? plural("sales.endsIn", w.days) : t(`sales.${w.key}`);
    return props.of.ends_at ? `${text}, ${formatDateTime(props.of.ends_at)}` : text;
  };
  return (
    <span class="flex flex-wrap items-center gap-x-2 gap-y-1">
      <Badge tone={discountTone[state()]}>{t(`sales.state_${state()}`)}</Badge>
      <span class="figures text-xs text-muted-foreground">{when()}</span>
    </span>
  );
}
