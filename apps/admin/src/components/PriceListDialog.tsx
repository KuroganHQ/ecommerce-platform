import {
  Alert,
  Button,
  Checkbox,
  Collapse,
  Dialog,
  labelClass,
  SelectField,
  showToast,
  TextField,
} from "@platform/ui";
import { createMutation, useQueryClient } from "@tanstack/solid-query";
import { createSignal, createUniqueId, For, Show } from "solid-js";
import { errorMessage, t } from "../i18n/index.ts";
import { api, type Schemas, submission, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";
import { CURRENCIES, type Currency } from "../lib/money.ts";
import { slugify } from "../lib/product-form.ts";
import { useMarkets } from "../lib/queries.ts";

type PriceList = Schemas["PriceList"];

export function PriceListDialog(props: {
  list: PriceList | "new";
  onClose: () => void;
  onCreated?: (list: PriceList) => void;
}) {
  const qc = useQueryClient();
  const markets = useMarkets();
  const formId = createUniqueId();
  const current = props.list === "new" ? undefined : props.list;
  const [name, setName] = createSignal(current?.name ?? "");
  const [typedCode, setTypedCode] = createSignal<string>();
  const [currency, setCurrency] = createSignal<Currency>(current?.currency ?? "CZK");
  const [marketIds, setMarketIds] = createSignal<string[]>(current?.market_ids ?? []);
  const code = () => typedCode() ?? slugify(name()).slice(0, 32).replace(/-+$/, "");
  const sameCurrency = () => (markets.data?.items ?? []).filter((m) => m.currency === currency());

  const create = submission();
  const save = createMutation(() => ({
    mutationFn: () => {
      if (current)
        return unwrap(
          api.PUT("/admin/v1/price-lists/{id}", {
            params: { header: tenantHeader(), path: { id: current.id } },
            body: { name: name().trim(), market_ids: marketIds() },
          }),
        );
      const body = {
        name: name().trim(),
        code: code().trim(),
        currency: currency(),
        market_ids: marketIds(),
      };
      return unwrap(
        api.POST("/admin/v1/price-lists", { params: { header: create.header(body) }, body }),
      );
    },
    onSuccess: async (list) => {
      if (!current) create.done();
      props.onClose();
      showToast({
        title: current ? t("common.saved") : t("common.created"),
        closeLabel: t("common.close"),
      });
      if (!current) props.onCreated?.(list);
      await qc.invalidateQueries({ queryKey: tenantKey("price-lists") });
      await qc.invalidateQueries({ queryKey: tenantKey("markets") });
    },
  }));

  return (
    <Dialog
      open
      onOpenChange={(open) => !open && props.onClose()}
      title={current?.name ?? t("priceLists.new")}
      footer={
        <>
          <Button onClick={() => props.onClose()}>{t("common.cancel")}</Button>
          <Button
            type="submit"
            form={formId}
            variant="confirm"
            loading={save.isPending}
            disabled={!name().trim()}
          >
            {current ? t("common.save") : t("common.create")}
          </Button>
        </>
      }
    >
      <form
        id={formId}
        class="flex flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          save.mutate();
        }}
      >
        <TextField
          label={t("priceLists.name")}
          value={name()}
          onChange={setName}
          required
          maxLength={200}
        />
        <Show when={!current}>
          <SelectField
            label={t("priceLists.currency")}
            value={currency()}
            options={CURRENCIES.map((c) => ({ value: c, label: c }))}
            onChange={(c) => {
              setCurrency(CURRENCIES.find((x) => x === c) ?? "CZK");
              setMarketIds([]);
            }}
          />
        </Show>
        <fieldset class="flex flex-col gap-2">
          <legend class={`${labelClass} mb-1`}>{t("priceLists.markets")}</legend>
          <p class="text-sm text-muted-foreground">{t("priceLists.marketsHint")}</p>
          <Show when={markets.isError}>
            <Alert tone="error">{errorMessage(markets.error)}</Alert>
          </Show>
          <For each={sameCurrency()}>
            {(m) => (
              <Checkbox
                label={m.name}
                checked={marketIds().includes(m.id)}
                onChange={(on) =>
                  setMarketIds(on ? [...marketIds(), m.id] : marketIds().filter((x) => x !== m.id))
                }
              />
            )}
          </For>
        </fieldset>
        <Show when={current}>
          {(list) => (
            <TextField
              readOnly
              label={t("priceLists.code")}
              description={t("priceLists.codeHint")}
              value={list().code}
              onChange={() => {}}
              inputClass="figures"
            />
          )}
        </Show>
        <Show when={!current}>
          <Collapse summary={t("priceLists.changeCode")}>
            <TextField
              hideLabel
              label={t("priceLists.code")}
              description={t("priceLists.codeHint")}
              value={code()}
              onChange={setTypedCode}
              inputClass="figures"
              maxLength={32}
            />
          </Collapse>
        </Show>
        <Show when={save.isError}>
          <Alert tone="error">{errorMessage(save.error)}</Alert>
        </Show>
      </form>
    </Dialog>
  );
}
