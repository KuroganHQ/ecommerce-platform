import { Alert, Button, Dialog, SearchBox } from "@platform/ui";
import { createQuery, keepPreviousData } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { locale, t } from "../../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import { tenantKey } from "../../lib/me.ts";
import { hoursText } from "../../lib/pickup-points.ts";
import { settledText } from "../../lib/search-text.ts";

export function PickupPoints(props: {
  marketId: string;
  methodId: string;
  country: string;
  postcode: string;
  streets: boolean;
  onClose: (point: Schemas["PickupPoint"] | null) => void;
}) {
  let root: HTMLDivElement | undefined;
  const [text, setText] = createSignal(props.postcode);
  const q = settledText(text);
  const search = createQuery(() => {
    const { marketId: market_id, methodId: method_id, country } = props;
    const query = { market_id, method_id, country, q: q() };
    return {
      queryKey: tenantKey("pickup-points", query),
      queryFn: () =>
        unwrap(
          api.GET("/admin/v1/orders/pickup-points", { params: { header: tenantHeader(), query } }),
        ),
      enabled: q().length > 1,
      placeholderData: keepPreviousData,
      retry: false,
    };
  });
  const askable = () => text().trim().length > 1;
  const answered = () => text().trim() === q() && !search.isPlaceholderData;
  const found = () => (askable() && !search.isError ? search.data : undefined);
  const summary = () => {
    const now = found();
    if (!askable()) return "";
    if (!answered() || (!now && search.isFetching)) return t("common.loading");
    if (!now) return "";
    if (now.total === 0) return t("newOrder.points.none");
    if (now.nearby) return t("newOrder.points.nearby", { postcode: q() });
    const shown = now.points.length;
    return shown < now.total
      ? t(props.streets ? "newOrder.points.more" : "newOrder.points.moreCode", {
          shown,
          count: now.total,
        })
      : t("newOrder.points.found", { count: now.total });
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => !open && props.onClose(null)}
      title={t("newOrder.choosePoint")}
      closeLabel={t("common.close")}
      placement="top"
    >
      <div ref={root} class="flex flex-col gap-3">
        <SearchBox
          label={t(props.streets ? "newOrder.points.search" : "newOrder.points.searchCode")}
          placeholder={t(props.streets ? "newOrder.points.search" : "newOrder.points.searchCode")}
          clearLabel={t("common.clearSearch")}
          value={text()}
          onChange={setText}
        />
        <p role="status" class="text-sm text-muted-foreground empty:hidden">
          {summary()}
        </p>
        <Show when={search.isError && askable() && answered()}>
          <Alert
            tone="error"
            actions={
              <Button
                onClick={() => {
                  root?.querySelector("input")?.focus();
                  void search.refetch();
                }}
              >
                {t("newOrder.points.retry")}
              </Button>
            }
          >
            {t("newOrder.points.failed")}
          </Alert>
        </Show>
        <ul
          aria-label={t("newOrder.choosePoint")}
          class="max-h-[50dvh] divide-y divide-border overflow-y-auto rounded-md border border-border empty:hidden"
        >
          <For each={found()?.points}>
            {({ kind, hours, needs_app, ...point }) => (
              <li>
                <button
                  type="button"
                  disabled={!answered()}
                  class="flex w-full flex-col gap-0.5 px-3 py-2 text-left text-sm hover:bg-muted focus-visible:-outline-offset-2 disabled:cursor-not-allowed disabled:opacity-60"
                  onClick={() => props.onClose(point)}
                >
                  <span class="font-semibold text-heading">{point.name}</span>
                  <span>{`${point.street}, ${point.zip} ${point.city}`}</span>
                  <span class="text-xs text-muted-foreground">
                    {[
                      t(`newOrder.points.${kind}`),
                      hoursText(hours, locale(), t("newOrder.points.nonstop")),
                      needs_app && t("newOrder.points.needsApp"),
                      !point.takes_cash && t("newOrder.points.noCash"),
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  </span>
                </button>
              </li>
            )}
          </For>
        </ul>
      </div>
    </Dialog>
  );
}
