import { createResource, For, Show } from "solid-js";
import { locale, planName, t } from "../i18n/index.ts";
import { formatNumber } from "../lib/analytics.ts";
import { signupStatus } from "../lib/signup.ts";
import { planMoney, priceOf } from "./PlanCards.tsx";

export function SignupPrices() {
  const [status] = createResource(() => signupStatus().catch(() => undefined));
  const offered = () => (status()?.plans.length ? status() : undefined);
  const currency = () => (locale() === "cs" ? "CZK" : "EUR");
  return (
    <Show when={offered()}>
      {(s) => (
        <section aria-labelledby="signup-prices" class="flex flex-col gap-3 text-sm">
          <h2 id="signup-prices" class="font-semibold text-heading">
            {t("signup.pricesTitle", { days: String(s().trial_days) })}
          </h2>
          <ul class="flex flex-col divide-y divide-border">
            <For each={s().plans}>
              {(plan) => (
                <li class="flex items-baseline justify-between gap-3 py-2">
                  <span class="flex flex-col">
                    <span class="font-semibold text-heading">{planName(plan.plan)}</span>
                    <span class="text-xs text-muted-foreground">
                      {t("signup.upTo", { products: formatNumber(plan.limits.products, locale()) })}
                    </span>
                  </span>
                  <span class="text-right">
                    {t("signup.aMonth", {
                      price: planMoney(priceOf(plan, currency()).month, currency()),
                    })}
                  </span>
                </li>
              )}
            </For>
          </ul>
          <p class="text-xs text-muted-foreground">{t("signup.pricesNote")}</p>
        </section>
      )}
    </Show>
  );
}
