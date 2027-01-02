import { Alert, Button, Card, Checkbox, Spinner } from "@platform/ui";
import { createMutation, createQuery } from "@tanstack/solid-query";
import { For, Match, Show, Switch } from "solid-js";
import { t } from "../../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import { tenantKey } from "../../lib/me.ts";
import type { Move, PlatformEntry, Rights } from "../../lib/moving.ts";
import { CopyRights } from "./Keys.tsx";
import { moveError } from "./shared.ts";

export function OldShop(props: {
  move: Move;
  platform: PlatformEntry;
  onChange: (m: Move) => void;
}) {
  const query = createQuery(() => ({
    queryKey: tenantKey("old-shop", props.move.id, props.move.updated_at),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/moves/{id}/old-shop", {
          params: { header: tenantHeader(), path: { id: props.move.id } },
        }),
      ),
    placeholderData: (before: Schemas["Connected"] | undefined) => before,
    retry: false,
    refetchOnWindowFocus: false,
  }));
  return (
    <Card labelledBy="move-old-shop" title={t("move.oldShop.title")}>
      <div class="flex flex-col gap-4 text-sm">
        <Switch>
          <Match when={query.isError}>
            <Alert
              tone="error"
              actions={
                <Button size="small" loading={query.isFetching} onClick={() => query.refetch()}>
                  {t("move.oldShop.retry")}
                </Button>
              }
            >
              {moveError(query.error)}
            </Alert>
          </Match>
          <Match when={query.data}>
            {(shop) => (
              <>
                <p role="status">
                  {t("move.oldShop.found", { name: shop().name, address: shop().address })}{" "}
                  <Show when={!shop().missing_rights.length}>{t("move.oldShop.all")}</Show>
                </p>
                <Show when={props.platform.rights}>
                  {(rights) => <Missing rights={rights()} missing={shop().missing_rights} />}
                </Show>
                <Show when={shop().missing_rights.length}>
                  <Button
                    class="self-start"
                    loading={query.isFetching}
                    onClick={() => query.refetch()}
                  >
                    {t("move.oldShop.retry")}
                  </Button>
                </Show>
                <Show when={shop().places.length > 1 || shop().places.some((p) => !p.chosen)}>
                  <Show when={!shop().places.some((p) => p.chosen)}>
                    <Alert tone="warning">{t("move.error.places_gone")}</Alert>
                  </Show>
                  <Places move={props.move} places={shop().places} onChange={props.onChange} />
                </Show>
              </>
            )}
          </Match>
          <Match when={query.isPending}>
            <p role="status" class="flex items-center gap-2.5">
              <Spinner />
              {t("move.oldShop.asking")}
            </p>
          </Match>
        </Switch>
      </div>
    </Card>
  );
}

function Missing(props: { rights: Rights; missing: string[] }) {
  const plain = () => props.missing.filter((r) => !props.rights.special[r]);
  const told = () => props.missing.flatMap((r) => props.rights.special[r] ?? []);
  return (
    <>
      <For each={told()}>
        {(right) => (
          <Alert tone="warning" title={t(right.text)}>
            <div class="flex flex-col gap-2">
              <For each={right.steps}>{(step) => <p>{t(step)}</p>}</For>
            </div>
          </Alert>
        )}
      </For>
      <Show when={plain().length}>
        <Alert tone="warning" title={t(props.rights.missing, { rights: plain().join(", ") })}>
          {t(props.rights.missingDo)}
        </Alert>
      </Show>
      <Show when={props.missing.some((r) => props.rights.all.includes(r))}>
        <CopyRights rights={props.rights} />
      </Show>
    </>
  );
}

function Places(props: {
  move: Move;
  places: Schemas["StockPlace"][];
  onChange: (m: Move) => void;
}) {
  const save = createMutation(() => ({
    mutationFn: (chosen: string[]) => {
      const all = chosen.length === props.places.length;
      return unwrap(
        api.PUT("/admin/v1/moves/{id}/access", {
          params: { header: tenantHeader(), path: { id: props.move.id } },
          body: { values: { places: all ? "" : chosen.join(",") } },
        }),
      );
    },
    onSuccess: props.onChange,
  }));
  const chosen = () => props.places.filter((p) => p.chosen).map((p) => p.id);
  const toggle = (id: string, on: boolean) =>
    save.mutate(on ? [...chosen(), id] : chosen().filter((c) => c !== id));
  return (
    <fieldset class="flex flex-col gap-2.5">
      <legend class="mb-1 font-semibold text-heading">{t("move.oldShop.places")}</legend>
      <p class="text-muted-foreground">{t("move.oldShop.placesHint")}</p>
      <For each={props.places}>
        {(place) => (
          <Checkbox
            label={place.name}
            checked={place.chosen}
            disabled={save.isPending || (place.chosen && chosen().length === 1)}
            onChange={(on) => toggle(place.id, on)}
          />
        )}
      </For>
      <Show when={save.isError}>
        <Alert tone="error">{moveError(save.error)}</Alert>
      </Show>
    </fieldset>
  );
}
