import { createQuery } from "@tanstack/solid-query";
import { For, Show } from "solid-js";
import { locale, planName, t } from "../i18n/index.ts";
import { signupStatus } from "../lib/signup.ts";
import { amount, planMoney, priceOf } from "./PlanCards.tsx";

/** What a new shop costs, before anybody gives an address. */
export function SignupPrices() {
  const status = createQuery(() => ({
    queryKey: ["signup"],
    queryFn: signupStatus,
    staleTime: Number.POSITIVE_INFINITY,
  }));
  const offered = () => (status.data?.plans.length ? status.data : undefined);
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
                      {t("signup.upTo", { products: amount("products", plan.limits.products) })}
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
