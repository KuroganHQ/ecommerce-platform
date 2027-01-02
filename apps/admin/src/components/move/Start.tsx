import { Alert, Button, Card, linkClass, Radio, SelectField, TextField } from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import { api, type Schemas, submission, unwrap } from "../../lib/api.ts";
import { type Move, PLATFORMS, platformOf } from "../../lib/moving.ts";
import { useMarkets } from "../../lib/queries.ts";
import { moveError } from "./shared.ts";

const NEVER = ["passwords", "orders", "cards", "gifts", "look"] as const;

export function NeverMoves() {
  return (
    <Card labelledBy="move-never" title={t("move.always.title")}>
      <ul class="flex list-disc flex-col gap-1.5 pl-5 text-sm">
        <For each={NEVER}>{(key) => <li>{t(`move.always.${key}`)}</li>}</For>
      </ul>
    </Card>
  );
}

export function Start(props: {
  from: string | undefined;
  address?: string;
  onStarted: (m: Move) => void;
}) {
  const markets = useMarkets();
  const keys = submission();
  const only = () => (PLATFORMS.length === 1 ? PLATFORMS[0]?.id : undefined);
  const [platform, setPlatform] = createSignal(props.from ? platformOf(props.from)?.id : only());
  const entry = () => platformOf(platform());
  const [chosenWay, setWay] = createSignal<Schemas["Way"]>();
  const way = () => entry()?.ways.find((w) => w === chosenWay()) ?? entry()?.ways[0];
  const [address, setAddress] = createSignal(props.address ?? "");
  const [market, setMarket] = createSignal("");
  const all = () => markets.data?.items ?? [];
  const marketId = () => market() || all().find((m) => m.is_default)?.id || all()[0]?.id || "";
  const start = createMutation(() => ({
    mutationFn: () => {
      const [from, by] = [entry(), way()];
      if (!from || !by) throw new Error(t("move.platform"));
      const body = { platform: from.id, way: by, address: address(), market_id: marketId() };
      return unwrap(api.POST("/admin/v1/moves", { params: { header: keys.header(body) }, body }));
    },
    onSuccess: (m) => {
      keys.done();
      props.onStarted(m);
    },
  }));
  return (
    <>
      <Card aria-label={t("move.steps.shop")}>
        <form
          class="flex flex-col gap-5"
          onSubmit={(e) => {
            e.preventDefault();
            start.mutate();
          }}
        >
          <fieldset class="flex flex-col gap-2.5">
            <legend class="mb-2 text-sm font-semibold text-heading">{t("move.platform")}</legend>
            <For each={PLATFORMS}>
              {(p) => (
                <Radio
                  name="platform"
                  label={p.name}
                  value={p.id}
                  checked={platform() === p.id}
                  onChange={() => setPlatform(p.id)}
                />
              )}
            </For>
            <p class="text-sm text-muted-foreground">
              <A href="/imports" class={linkClass}>
                {t("move.other")}
              </A>
              . {t("move.otherHint")}
            </p>
          </fieldset>
          <Show when={(entry()?.ways.length ?? 0) > 1}>
            <fieldset class="flex flex-col gap-2.5">
              <legend class="mb-2 text-sm font-semibold text-heading">{t("move.way.title")}</legend>
              <For each={entry()?.ways}>
                {(w) => (
                  <Radio
                    name="way"
                    label={t(`move.way.${w}`)}
                    description={t(`move.way.${w}Hint`)}
                    value={w}
                    checked={way() === w}
                    onChange={() => setWay(w)}
                  />
                )}
              </For>
            </fieldset>
          </Show>
          <div class="grid gap-4" classList={{ "sm:grid-cols-2": all().length > 1 }}>
            <TextField
              label={t("move.address")}
              description={t("move.addressHint")}
              placeholder="www.vas-obchod.cz"
              inputMode="url"
              autocomplete="url"
              required
              value={address()}
              onChange={setAddress}
            />
            <Show when={all().length > 1}>
              <SelectField
                label={t("move.market")}
                description={t("move.marketHint")}
                value={marketId()}
                onChange={setMarket}
                options={all().map((m) => ({ value: m.id, label: m.name }))}
              />
            </Show>
          </div>
          <Show when={start.isError}>
            <Alert tone="error">{moveError(start.error)}</Alert>
          </Show>
          <div class="border-t border-border pt-4">
            <Button
              type="submit"
              variant="confirm"
              disabled={!platform() || !marketId()}
              loading={start.isPending}
            >
              {t("move.begin")}
            </Button>
          </div>
        </form>
      </Card>
      <NeverMoves />
    </>
  );
}
