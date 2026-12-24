import { Alert, Card, Collapse } from "@platform/ui";
import { For, type JSX, Show } from "solid-js";
import { t } from "../i18n/index.ts";
import type { Schemas } from "../lib/api.ts";
import { Th, tableClass, tdClass } from "./Page.tsx";

const MAIN = ["products", "new_products", "updated_products", "skipped_items"] as const;
const MORE = ["variants", "new_categories", "new_parameters", "new_images", "redirects"] as const;
const FIELDS = ["name", "price", "url", "image", "category", "brand", "ean"] as const;
const PROBLEMS = [
  "currency_mismatch",
  "image_failed",
  "invalid_ean",
  "invalid_item_id",
  "invalid_json_ld",
  "missing_name",
  "page_failed",
  "product_failed",
  "product_in_several_groups",
  "sitemap_failed",
  "sitemap_invalid",
  "sku_conflict",
] as const;
const COLLISIONS = ["redirect", "slug", "item_id"] as const;

const known = <K extends string>(keys: readonly K[], v: string) => keys.find((k) => k === v);

export const Fact = (props: { label: string; value: number }) => (
  <div class="flex flex-col gap-1">
    <dt class="text-sm text-muted-foreground">{props.label}</dt>
    <dd class="figures text-lg font-semibold text-heading">{props.value}</dd>
  </div>
);

function Items(props: {
  title: string;
  summary: string;
  rows: { item: string; what: string; detail: string }[];
}): JSX.Element {
  return (
    <Show when={props.rows.length}>
      <Collapse summary={props.summary}>
        <table class={tableClass} aria-label={props.title}>
          <thead>
            <tr>
              <Th>{t("content.itemId")}</Th>
              <Th>{t("content.detail")}</Th>
            </tr>
          </thead>
          <tbody>
            <For each={props.rows}>
              {(row) => (
                <tr class="align-top">
                  <td class={`${tdClass} font-mono text-xs break-all`}>{row.item}</td>
                  <td class={`${tdClass} wrap-anywhere`}>
                    {row.what}
                    <p class="text-xs text-muted-foreground">{row.detail}</p>
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </Collapse>
    </Show>
  );
}

export function ImportReport(props: { report: Schemas["ImportReport"] }) {
  const missing = () => Object.entries(props.report.missing);
  const fieldName = (name: string) => {
    const field = known(FIELDS, name);
    return field ? t(`content.field_${field}`) : name;
  };
  return (
    <Card aria-label={t("content.report")} title={t("content.report")}>
      <div class="flex flex-col gap-4">
        <dl class="grid grid-cols-2 gap-4 @2xl:grid-cols-4">
          <For each={MAIN}>
            {(key) => <Fact label={t(`content.${key}`)} value={props.report[key]} />}
          </For>
        </dl>
        <p class="text-sm text-muted-foreground">
          {t("content.itemsInSource", { items: props.report.items })}
        </p>
        <Show when={missing().length}>
          <Alert tone="info" title={t("content.missingFields")}>
            <ul>
              <For each={missing()}>
                {([field, count]) => (
                  <li>
                    {fieldName(field)}: {t("content.missingIn", { count })}
                  </li>
                )}
              </For>
            </ul>
          </Alert>
        </Show>
        <div class="flex flex-col gap-1">
          <Items
            title={t("content.problems")}
            summary={t("content.showProblems", { count: props.report.problems.length })}
            rows={props.report.problems.map((p) => {
              const code = known(PROBLEMS, p.code);
              return {
                item: p.item_id,
                what: code ? t(`content.problem_${code}`) : p.code,
                detail: p.detail,
              };
            })}
          />
          <Items
            title={t("content.collisions")}
            summary={t("content.showCollisions", { count: props.report.collisions.length })}
            rows={props.report.collisions.map((c) => {
              const kind = known(COLLISIONS, c.kind);
              return {
                item: c.item_id,
                what: kind ? t(`content.collision_${kind}`) : c.kind,
                detail: c.value,
              };
            })}
          />
          <Collapse summary={t("content.showMore")}>
            <dl class="grid grid-cols-2 gap-4 @2xl:grid-cols-5">
              <For each={MORE}>
                {(key) => <Fact label={t(`content.${key}`)} value={props.report[key]} />}
              </For>
            </dl>
          </Collapse>
        </div>
        <Show when={props.report.truncated}>
          <p class="text-sm text-muted-foreground">{t("content.truncated")}</p>
        </Show>
      </div>
    </Card>
  );
}
