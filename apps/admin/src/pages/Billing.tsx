import { Alert, Button, Card, EmptyState, PermissionDenied, ProgressBar } from "@platform/ui";
import { useSearchParams } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, type JSX, Match, Show, Switch } from "solid-js";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { METERS, type Plan, PlanCards, planMoney } from "../components/PlanCards.tsx";
import { PlanIncluded } from "../components/PlanIncluded.tsx";
import { errorMessage, formatDate, locale, planName, plural, t } from "../i18n/index.ts";
import { formatNumber, formatPercent } from "../lib/analytics.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { formatMoney } from "../lib/money.ts";
import { daysUntil } from "../lib/plan.ts";

type Overview = Schemas["BillingOverview"];
type Subscription = Schemas["ShopSubscription"];
type Choice = Schemas["PlanChoice"];

const ASK_AGAIN_MS = 4_000;
const NEARLY = 0.9;

export default function Billing() {
  const { can } = useMembership();
  const qc = useQueryClient();
  const [params] = useSearchParams();
  const fromStripe = () => params.checkout === "done" || params.portal === "done";
  const waiting = (b: Overview | undefined) =>
    params.checkout === "done" && b?.checkout_open === true;

  const billing = createQuery(() => ({
    queryKey: tenantKey("billing"),
    queryFn: async () => {
      const params = { header: tenantHeader() };
      const b = await unwrap(
        fromStripe()
          ? api.POST("/admin/v1/billing/refresh", { params })
          : api.GET("/admin/v1/billing", { params }),
      );
      qc.setQueryData(tenantKey("plan"), { shop: b.shop, limits: b.limits });
      return b;
    },
    enabled: can("owner"),
    refetchInterval: (q) => (waiting(q.state.data) ? ASK_AGAIN_MS : false),
  }));

  const redirect = createMutation(() => ({
    mutationFn: (choice: Choice | null) => {
      const params = { header: tenantHeader() };
      return unwrap(
        choice
          ? api.POST("/admin/v1/billing/checkout", { params, body: choice })
          : api.POST("/admin/v1/billing/portal", { params }),
      );
    },
    onSuccess: (r) => window.location.assign(r.url),
  }));

  return (
    <Show
      when={can("owner")}
      fallback={
        <>
          <PageHeader title={t("billing.title")} />
          <PermissionDenied
            title={t("common.forbiddenTitle")}
            description={t("billing.askOwner")}
          />
        </>
      }
    >
      <PageHeader title={t("billing.title")} description={t("billing.lead")} />
      <QueryState query={billing}>
        {(b) => (
          <div class="flex flex-col gap-6">
            <Show when={params.checkout === "done"}>
              <Show
                when={b.shop.state === "subscribed" && b.shop}
                fallback={
                  <Show when={waiting(b)}>
                    <Alert live>{t("billing.confirming")}</Alert>
                  </Show>
                }
              >
                {(shop) => (
                  <Alert live tone="success">
                    {t("billing.thanks", { plan: planName(shop().plan) })}
                  </Alert>
                )}
              </Show>
            </Show>
            <Show when={redirect.isError}>
              <Alert tone="error">{errorMessage(redirect.error)}</Alert>
            </Show>
            <State overview={b} busy={redirect.isPending} onPortal={() => redirect.mutate(null)} />
            <Show when={b.shop.state !== "managed"}>
              <Usage overview={b} />
              <Show
                when={b.configured}
                fallback={
                  <EmptyState
                    icon="settings"
                    title={t("billing.notConfiguredTitle")}
                    description={t("billing.notConfiguredDesc")}
                  />
                }
              >
                <Plans
                  overview={b}
                  busy={redirect.isPending ? redirect.variables : undefined}
                  onChoose={(choice) => redirect.mutate(choice)}
                />
                <PlanIncluded />
              </Show>
            </Show>
          </div>
        )}
      </QueryState>
    </Show>
  );
}

function State(props: { overview: Overview; busy: boolean; onPortal: () => void }) {
  const shop = () => props.overview.shop;
  const open = () => {
    const s = props.overview.subscription;
    return s?.open ? s : undefined;
  };
  const portal = (variant: "confirm" | "default", label: string) => (
    <Button variant={variant} loading={props.busy} onClick={() => props.onPortal()}>
      {label}
    </Button>
  );
  const unpaid = () => open() !== undefined && shop().state !== "subscribed";
  const invoices = () =>
    props.overview.has_account ? portal("default", t("billing.invoices")) : undefined;
  return (
    <Switch>
      <Match when={shop().state === "managed"}>
        <Alert title={t("billing.managedTitle")} actions={invoices()}>
          {t("billing.managedDesc")}
        </Alert>
      </Match>
      <Match when={shop().state === "subscribed" && open()}>
        {(s) => (
          <Card labelledBy="plan-now" title={planName(s().plan)}>
            <div class="flex flex-col gap-4">
              <Show when={s().status === "past_due"}>
                <Alert tone="turn">{t("billing.pastDue")}</Alert>
              </Show>
              <div class="flex flex-wrap items-end justify-between gap-4">
                <div class="flex flex-col gap-1">
                  <p class="text-xl font-bold text-heading">{cost(s())}</p>
                  <p class="text-sm">{next(s())}</p>
                </div>
                {portal(s().status === "past_due" ? "confirm" : "default", t("billing.manage"))}
              </div>
            </div>
          </Card>
        )}
      </Match>
      <Match when={whenOf(shop())}>
        {(w) => (
          <Alert
            tone={w().tone}
            title={w().title}
            actions={unpaid() ? portal("confirm", t("billing.payNow")) : invoices()}
          >
            {unpaid() ? t("billing.unpaid") : w().text}
          </Alert>
        )}
      </Match>
    </Switch>
  );
}

function cost(s: Subscription): string {
  if (s.amount_minor == null || !s.currency) return planName(s.plan);
  const price =
    s.amount_minor % 100
      ? formatMoney(s.amount_minor, s.currency, locale())
      : planMoney(s.amount_minor, s.currency);
  return t(s.interval === "year" ? "billing.costYear" : "billing.costMonth", { price });
}

function next(s: Subscription): JSX.Element {
  if (!s.current_period_end) return undefined;
  const date = formatDate(s.current_period_end);
  if (s.cancel_at_period_end) return t("billing.endsOn", { date });
  return t(s.status === "trialing" ? "billing.firstPayment" : "billing.nextPayment", { date });
}

function whenOf(shop: Overview["shop"]) {
  if (shop.state === "trial" && !shop.ends_at)
    return { tone: "info", title: t("billing.openTrialTitle"), text: undefined } as const;
  if (shop.state === "trial" && shop.ends_at) {
    const title = t("billing.trialTitle", { date: formatDate(shop.ends_at) });
    const text = `${plural("billing.daysLeft", daysUntil(shop.ends_at))} ${t("billing.trialDesc")}`;
    return { tone: "info", title, text } as const;
  }
  if (shop.state === "grace") {
    const title = t("billing.graceTitle", { date: formatDate(shop.closes_at) });
    return { tone: "turn", title, text: t("billing.graceDesc") } as const;
  }
  if (shop.state === "closed") {
    const text = t("billing.closedDesc", { date: formatDate(shop.closed_at) });
    return { tone: "error", title: t("billing.closedTitle"), text } as const;
  }
  return undefined;
}

function Usage(props: { overview: Overview }) {
  return (
    <Show when={props.overview.limits}>
      {(limits) => (
        <Card
          labelledBy="plan-usage"
          title={t("billing.usage")}
          description={t("billing.usageNote")}
        >
          <ul class="grid gap-x-8 gap-y-4 @2xl:grid-cols-2">
            <For each={[...METERS, "experiments"] as const}>
              {(meter) => (
                <Show when={limits()[meter]}>
                  {(allowed) => {
                    const used = () => props.overview.usage[meter];
                    const near = () => used() >= allowed() * NEARLY;
                    const number = (n: number) => formatNumber(n, locale());
                    return (
                      <li class="flex flex-col gap-1.5">
                        <p class="flex items-baseline justify-between gap-3 text-sm">
                          <span>{t(`billing.meters.${meter}`)}</span>
                          <span
                            class="figures text-right"
                            classList={{
                              "font-semibold text-warning-700": near(),
                              "text-muted-foreground": !near(),
                            }}
                          >
                            {meter === "ai_tokens"
                              ? formatPercent(used() / allowed(), locale(), 0)
                              : t("billing.usedOf", {
                                  used: number(used()),
                                  allowed: number(allowed()),
                                })}
                          </span>
                        </p>
                        <ProgressBar
                          label={t(`billing.meters.${meter}`)}
                          value={Math.min(used(), allowed())}
                          max={allowed()}
                          tone={near() ? "warning" : "info"}
                        />
                      </li>
                    );
                  }}
                </Show>
              )}
            </For>
          </ul>
        </Card>
      )}
    </Show>
  );
}

function Plans(props: {
  overview: Overview;
  busy: Choice | null | undefined;
  onChoose: (choice: Choice) => void;
}) {
  const subscription = () => props.overview.subscription;
  const open = () => subscription()?.open === true;
  const [interval, setInterval] = createSignal<Choice["interval"]>(
    subscription()?.interval ?? "month",
  );
  const [currency, setCurrency] = createSignal<Choice["currency"]>(
    (open() && subscription()?.currency) || props.overview.currency,
  );
  const current = () => (open() ? subscription()?.plan : undefined);
  const action = (plan: Plan) => {
    const choice = () => ({ plan: plan.plan, interval: interval(), currency: currency() });
    return (
      <Button
        block
        variant={props.overview.fits === plan.plan ? "confirm" : "default"}
        loading={props.busy?.plan === plan.plan}
        disabled={props.busy !== undefined}
        onClick={() => props.onChoose(choice())}
      >
        {t("billing.choose", { plan: planName(plan.plan) })}
      </Button>
    );
  };
  return (
    <section aria-labelledby="plan-offer" class="flex flex-col gap-4">
      <div class="flex flex-col gap-1">
        <h2 id="plan-offer" class="text-base font-semibold text-heading">
          {t("billing.plans")}
        </h2>
        <p class="text-sm text-muted-foreground">
          <Show when={!open()} fallback={t("billing.changeNote")}>
            {props.overview.first_payment_at
              ? t("billing.paysLater", { date: formatDate(props.overview.first_payment_at) })
              : t("billing.paysNow")}
          </Show>
        </p>
      </div>
      <PlanCards
        plans={props.overview.plans}
        interval={interval()}
        onInterval={setInterval}
        currency={currency()}
        onCurrency={setCurrency}
        currencyFixed={open()}
        usage={props.overview.usage}
        current={current()}
        fits={props.overview.fits}
        action={open() ? undefined : action}
      />
    </section>
  );
}
