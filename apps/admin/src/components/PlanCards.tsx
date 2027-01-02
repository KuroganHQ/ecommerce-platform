import { Badge, Icon, SegmentedControl } from "@platform/ui";
import { For, type JSX, Show } from "solid-js";
import { locale, planName, t } from "../i18n/index.ts";
import { formatNumber } from "../lib/analytics.ts";
import type { Schemas } from "../lib/api.ts";

export type Plan = Schemas["PlanOffer"];
type Usage = Schemas["PlanUsage"];
type Interval = Schemas["BillingInterval"];
type Currency = Schemas["BillingCurrency"];

export const METERS = ["products", "staff", "markets", "emails", "ai_tokens"] as const;
const FEATURES = ["experiments", "theme_code"] as const;

/** Plans cost whole crowns and euros. */
export const planMoney = (minor: number, currency: string) =>
  new Intl.NumberFormat(locale(), {
    style: "currency",
    currency,
    currencyDisplay: "narrowSymbol",
    maximumFractionDigits: 0,
  }).format(minor / 100);

export const priceOf = (plan: Plan, currency: Currency) => plan[currency === "CZK" ? "czk" : "eur"];

export function amount(meter: (typeof METERS)[number], n: number): string {
  if (meter !== "ai_tokens") return formatNumber(n, locale());
  return new Intl.NumberFormat(locale(), { notation: "compact", maximumFractionDigits: 1 }).format(
    n,
  );
}

export function PlanCards(props: {
  plans: Plan[];
  interval: Interval;
  onInterval: (interval: Interval) => void;
  currency: Currency;
  onCurrency: (currency: Currency) => void;
  /** Once a shop pays, its currency stays. */
  currencyFixed: boolean;
  usage: Usage;
  current: Plan["plan"] | undefined;
  fits: Plan["plan"] | null | undefined;
  action: (plan: Plan) => JSX.Element;
}) {
  return (
    <div class="flex flex-col gap-4">
      <div class="flex flex-wrap items-center gap-x-4 gap-y-2">
        <SegmentedControl
          label={t("billing.howOften")}
          hideLabel
          options={[
            { value: "month", label: t("billing.monthly") },
            { value: "year", label: t("billing.yearly") },
          ]}
          value={props.interval}
          onChange={(v) => props.onInterval(v === "year" ? "year" : "month")}
        />
        <Show when={!props.currencyFixed}>
          <SegmentedControl
            label={t("billing.currency")}
            hideLabel
            options={[
              { value: "CZK", label: "Kč" },
              { value: "EUR", label: "€" },
            ]}
            value={props.currency}
            onChange={(v) => props.onCurrency(v === "EUR" ? "EUR" : "CZK")}
          />
        </Show>
        <p class="text-sm text-muted-foreground">{t("billing.yearNote")}</p>
      </div>
      <ul class="grid gap-4 @3xl:grid-cols-3">
        <For each={props.plans}>{(plan) => <PlanCard {...props} plan={plan} />}</For>
      </ul>
    </div>
  );
}

function PlanCard(props: Parameters<typeof PlanCards>[0] & { plan: Plan }) {
  const price = () => priceOf(props.plan, props.currency);
  const marked = () => (props.current ?? props.fits) === props.plan.plan;
  const over = (used: number, allowed: number) => used > allowed;
  return (
    <li
      class="flex min-w-0 flex-col gap-4 rounded-lg border bg-background p-4 sm:p-5"
      classList={{
        "border-primary ring-1 ring-primary": marked(),
        "border-border": !marked(),
      }}
    >
      <div class="flex flex-col gap-1">
        <div class="flex min-h-6 flex-wrap items-center justify-between gap-2">
          <h3 class="text-base font-semibold text-heading">{planName(props.plan.plan)}</h3>
          <Show when={props.current === props.plan.plan}>
            <Badge tone="success">{t("billing.current")}</Badge>
          </Show>
          <Show when={!props.current && props.fits === props.plan.plan}>
            <Badge tone="info">{t("billing.fits")}</Badge>
          </Show>
        </div>
        <p class="text-sm text-muted-foreground">{t(`billing.for.${props.plan.plan}`)}</p>
      </div>
      <div class="flex flex-col gap-0.5">
        <p class="flex flex-wrap items-baseline gap-x-1.5">
          <span class="text-2xl font-bold text-heading">
            {planMoney(price()[props.interval], props.currency)}
          </span>
          <span class="text-sm text-muted-foreground">
            {t(props.interval === "year" ? "billing.aYear" : "billing.aMonth")}
          </span>
        </p>
        <p class="text-xs text-muted-foreground">
          {props.interval === "year"
            ? t("billing.withoutVatYear", {
                price: planMoney(price().year / 12, props.currency),
              })
            : t("billing.withoutVat")}
        </p>
      </div>
      <div class="flex min-h-control flex-col">{props.action(props.plan)}</div>
      <dl class="flex flex-col divide-y divide-border text-sm">
        <For each={METERS}>
          {(meter) => (
            <div class="flex items-baseline justify-between gap-3 py-2">
              <dt class="text-muted-foreground">{t(`billing.rows.${meter}`)}</dt>
              <dd class="text-right">
                <span class="figures font-semibold text-heading">
                  {amount(meter, props.plan.limits[meter])}
                </span>
                <Show when={over(props.usage[meter], props.plan.limits[meter])}>
                  <span class="block text-xs text-warning-700">
                    {t("billing.youHave", { used: amount(meter, props.usage[meter]) })}
                  </span>
                </Show>
              </dd>
            </div>
          )}
        </For>
        <For each={FEATURES}>
          {(feature) => (
            <div class="flex items-center justify-between gap-3 py-2">
              <dt class="text-muted-foreground">{t(`billing.rows.${feature}`)}</dt>
              <dd
                classList={{
                  "text-success-600": props.plan.limits[feature],
                  "text-muted-foreground": !props.plan.limits[feature],
                }}
              >
                <Show when={props.plan.limits[feature]} fallback={t("common.no")}>
                  <Icon name="check" label={t("common.yes")} />
                </Show>
              </dd>
            </div>
          )}
        </For>
      </dl>
    </li>
  );
}
