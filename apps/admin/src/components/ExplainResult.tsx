import { Badge, Collapse } from "@platform/ui";
import { For, Show } from "solid-js";
import { t } from "../i18n/index.ts";
import type { Schemas } from "../lib/api.ts";
import { viewMoney } from "./order/shared.tsx";
import { Th, tableClass, tdClass } from "./Page.tsx";

type Explain = Schemas["RecommendationExplain"];

const wide = "hidden sm:table-cell";

const score = (n: number) => (Number.isInteger(n) ? String(n) : n.toFixed(2));

export function ExplainResult(props: { data: Explain }) {
  const r = () => props.data.result;
  return (
    <div class="flex flex-col gap-4">
      <p class="text-sm text-muted-foreground">
        {t("recommendations.chain")}:{" "}
        {r()
          .chain.map((s) => t(`recommendations.strategy_${s}`))
          .join(" → ") || "—"}
      </p>
      <Show when={props.data.affinity?.scores.length}>
        <p class="text-sm text-muted-foreground">
          {t("recommendations.affinity")}:{" "}
          {(props.data.affinity?.scores ?? [])
            .slice(0, 6)
            .map((a) => `${a.key} (${score(a.score)})`)
            .join(", ")}
        </p>
      </Show>
      <Show
        when={r().items.length > 0}
        fallback={<p class="text-sm text-muted-foreground">{t("recommendations.noResults")}</p>}
      >
        <div class="overflow-hidden rounded-md border border-border">
          <table class={tableClass}>
            <caption class="sr-only">{t("recommendations.results")}</caption>
            <thead>
              <tr>
                <Th>{t("recommendations.product")}</Th>
                <Th class={`${wide} text-right`}>{t("recommendations.price")}</Th>
                <Th>{t("recommendations.strategy")}</Th>
                <Th class={`${wide} text-right`}>{t("recommendations.score")}</Th>
              </tr>
            </thead>
            <tbody>
              <For each={r().items}>
                {(i) => (
                  <tr>
                    <td class={tdClass}>
                      <span class="font-semibold text-heading">{i.product.name}</span>
                      <span class="figures block text-xs text-muted-foreground sm:hidden">
                        {viewMoney(i.product.price)}
                      </span>
                    </td>
                    <td class={`${tdClass} ${wide} figures text-right`}>
                      {viewMoney(i.product.price)}
                    </td>
                    <td class={tdClass}>
                      <Badge tone="info">{t(`recommendations.strategy_${i.strategy}`)}</Badge>
                    </td>
                    <td class={`${tdClass} ${wide} figures text-right`}>{score(i.score)}</td>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
        </div>
      </Show>
      <Show when={r().skipped.length > 0}>
        <Collapse summary={t("recommendations.skipped", { n: String(r().skipped.length) })}>
          <ul class="flex flex-col gap-1 text-sm">
            <For each={r().skipped}>
              {(s) => (
                <li class="flex flex-wrap items-center gap-2">
                  <span>{props.data.names[s.product_id] ?? s.product_id}</span>
                  <Badge tone="neutral">{t(`recommendations.reason_${s.reason}`)}</Badge>
                  <span class="text-xs text-muted-foreground">
                    {t(`recommendations.strategy_${s.strategy}`)}
                  </span>
                </li>
              )}
            </For>
          </ul>
        </Collapse>
      </Show>
    </div>
  );
}
