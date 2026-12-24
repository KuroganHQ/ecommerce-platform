import { Badge } from "@platform/ui";
import { formatDate, plural, t } from "../i18n/index.ts";
import { discountState, discountTone, discountWhen } from "../lib/discounts.ts";

export function DiscountStatus(props: { of: Parameters<typeof discountState>[0] }) {
  const state = () => discountState(props.of);
  const when = () => {
    const w = discountWhen(props.of);
    if (!w) return undefined;
    if (w.key === "endsIn") return plural("sales.endsIn", w.days);
    return "date" in w ? t(`sales.${w.key}`, { date: formatDate(w.date) }) : t(`sales.${w.key}`);
  };
  return (
    <span class="flex flex-wrap items-center gap-x-2 gap-y-1">
      <Badge tone={discountTone[state()]}>{t(`sales.state_${state()}`)}</Badge>
      <span class="figures text-xs text-muted-foreground">{when()}</span>
    </span>
  );
}
