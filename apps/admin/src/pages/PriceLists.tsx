import { Button, Card, EmptyState } from "@platform/ui";
import { A, useNavigate } from "@solidjs/router";
import { createSignal, For, Show } from "solid-js";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { PriceListDialog } from "../components/PriceListDialog.tsx";
import { RowMenu, rowTitleClass } from "../components/Row.tsx";
import { t } from "../i18n/index.ts";
import type { Schemas } from "../lib/api.ts";
import { useMembership } from "../lib/me.ts";
import { useMarkets, usePriceLists } from "../lib/queries.ts";

type PriceList = Schemas["PriceList"];

export default function PriceLists() {
  const { can } = useMembership();
  const navigate = useNavigate();
  const lists = usePriceLists();
  const markets = useMarkets();
  const [editing, setEditing] = createSignal<PriceList | "new">();
  const used = (l: PriceList) =>
    l.market_ids.length === 0
      ? t("priceLists.notUsed")
      : (markets.data?.items ?? [])
          .filter((m) => l.market_ids.includes(m.id))
          .map((m) => m.name)
          .join(", ");
  const newButton = () => (
    <Show when={can("admin")}>
      <Button variant="confirm" icon="plus" onClick={() => setEditing("new")}>
        {t("priceLists.new")}
      </Button>
    </Show>
  );

  return (
    <>
      <PageHeader
        title={t("priceLists.title")}
        description={t("priceLists.desc")}
        actions={newButton()}
      />
      <QueryState query={lists}>
        {(data) => (
          <Show
            when={data.items.length > 0}
            fallback={
              <EmptyState
                icon="tag"
                title={t("priceLists.emptyTitle")}
                description={t("priceLists.emptyDesc")}
                action={newButton()}
              />
            }
          >
            <Card padding="none">
              <table class={tableClass}>
                <thead>
                  <tr>
                    <Th>{t("priceLists.name")}</Th>
                    <Th class="hidden @xl:table-cell">{t("priceLists.usedIn")}</Th>
                    <Th>{t("priceLists.currency")}</Th>
                    <Show when={can("admin")}>
                      <Th srOnly>{t("common.actions")}</Th>
                    </Show>
                  </tr>
                </thead>
                <tbody>
                  <For each={data.items}>
                    {(l) => (
                      <tr class="relative hover:bg-subtle">
                        <td class={tdClass}>
                          <A class={rowTitleClass} href={`/price-lists/${l.id}`}>
                            {l.name}
                          </A>
                          <p class="text-xs text-muted-foreground @xl:hidden">{used(l)}</p>
                        </td>
                        <td class={`${tdClass} hidden @xl:table-cell`}>{used(l)}</td>
                        <td class={tdClass}>{l.currency}</td>
                        <Show when={can("admin")}>
                          <td class={`${tdClass} w-10 text-right`}>
                            <RowMenu
                              name={l.name}
                              items={[
                                {
                                  label: t("priceLists.settings"),
                                  onSelect: () => setEditing(l),
                                },
                              ]}
                            />
                          </td>
                        </Show>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </Card>
          </Show>
        )}
      </QueryState>
      <Show keyed when={editing()}>
        {(list) => (
          <PriceListDialog
            list={list}
            onClose={() => setEditing(undefined)}
            onCreated={(created) => navigate(`/price-lists/${created.id}`)}
          />
        )}
      </Show>
    </>
  );
}
