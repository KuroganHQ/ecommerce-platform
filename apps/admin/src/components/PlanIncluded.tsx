import { Card, Icon } from "@platform/ui";
import { For } from "solid-js";
import type { Dictionary } from "../i18n/en.ts";
import { type TextKey, t } from "../i18n/index.ts";

type Included = Dictionary["billing"]["included"];

const GROUPS: { [G in keyof Included]: readonly Exclude<keyof Included[G], "title">[] } = {
  orders: ["fee", "domain", "invoices", "returns", "tax"],
  payments: ["cards", "transfer", "cash", "carriers", "labels"],
  marketing: ["newsletter", "flows", "sales", "reviews", "feeds", "ads"],
  ai: ["theme", "texts", "assistant", "reviews", "insights"],
  design: ["presets", "sections", "blog", "languages"],
  running: ["move", "data", "safety", "apps", "reports"],
};

export function PlanIncluded() {
  return (
    <Card
      labelledBy="every-plan"
      title={t("billing.everyPlan")}
      description={t("billing.everyPlanNote")}
    >
      <div class="grid gap-x-8 gap-y-6 @2xl:grid-cols-2 @4xl:grid-cols-3">
        <For each={Object.entries(GROUPS)}>
          {([group, items]) => (
            <div class="flex flex-col gap-2">
              <h3 class="text-sm font-semibold text-heading">
                {t(`billing.included.${group}.title` as TextKey)}
              </h3>
              <ul class="flex flex-col gap-1.5 text-sm">
                <For each={items}>
                  {(item) => (
                    <li class="flex gap-2">
                      <Icon name="check" size={16} class="mt-0.5 shrink-0 text-success-600" />
                      {t(`billing.included.${group}.${item}` as TextKey)}
                    </li>
                  )}
                </For>
              </ul>
            </div>
          )}
        </For>
      </div>
    </Card>
  );
}
