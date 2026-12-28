import {
  Alert,
  Badge,
  Button,
  Card,
  Checkbox,
  Collapse,
  ConfirmDialog,
  Dialog,
  EmptyState,
  linkClass,
  SelectField,
  showToast,
  TextField,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, useQueryClient } from "@tanstack/solid-query";
import { createSignal, createUniqueId, For, Index, Show } from "solid-js";
import { ApiProblem, MarketSettings, TranslationFields } from "../components/CheckoutSettings.tsx";
import { DispatchCalendar } from "../components/DispatchCalendar.tsx";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { RowButton, RowMenu } from "../components/Row.tsx";
import { locale, t } from "../i18n/index.ts";
import { api, type Schemas, submission, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { nameOf as moduleName, useModules } from "../lib/modules.ts";
import { formatMoney } from "../lib/money.ts";
import { useMarkets, useShippingMethods } from "../lib/queries.ts";
import {
  kilograms,
  recordingAsk,
  recordingUnconfirmed,
  type ShippingForm,
  shippingForm,
  shippingInput,
} from "../lib/shipping-form.ts";

const carriers = Object.keys({
  packeta_pickup: true,
  packeta_home: true,
  ppl: true,
  gls_address: true,
  inpost_address: true,
  inpost_point: true,
  dpd_cz_address: true,
  gls_point: true,
  dpd_cz_point: true,
  balikovna_point: true,
  personal_pickup: true,
} satisfies Record<Schemas["Carrier"], true>) as Schemas["Carrier"][];
type Market = Schemas["Market"];
type Method = Schemas["ShippingMethod"];
type Target = Method | "new";

const done = (title: string) => showToast({ title, closeLabel: t("common.close") });

const nameOf = (m: Method, market: Market) =>
  m.name_i18n[locale()] ||
  m.name_i18n[market.default_locale] ||
  Object.values(m.name_i18n)[0] ||
  t(`carriers.${m.carrier}`);

export default function ShippingMethods() {
  const { can } = useMembership();
  const markets = useMarkets();
  const [editing, setEditing] = createSignal<Target>();
  return (
    <>
      <PageHeader
        title={t("nav.shippingMethods")}
        description={can("admin") ? t("shipping.lead") : t("shipping.adminOnly")}
        actions={
          <Show when={can("admin") && markets.data?.items.length}>
            <Button variant="confirm" icon="plus" onClick={() => setEditing("new")}>
              {t("shipping.new")}
            </Button>
          </Show>
        }
      />
      <MarketSettings>
        {(market) => (
          <>
            <Methods market={market} onEdit={setEditing} />
            <Show when={editing()} keyed>
              {(target) => (
                <MethodDialog
                  market={market}
                  target={target}
                  onClose={() => setEditing(undefined)}
                />
              )}
            </Show>
          </>
        )}
      </MarketSettings>
      <DispatchCalendar />
    </>
  );
}

const STATES = {
  offered: { tone: "success", label: "shipping.offered" },
  notOffered: { tone: "neutral", label: "shipping.notOffered" },
  loading: { tone: "neutral", label: "common.loading" },
  notKnown: { tone: "warning", label: "modules.notKnown" },
} as const;

const State = (props: { of: keyof typeof STATES }) => (
  <Badge tone={STATES[props.of].tone}>{t(STATES[props.of].label)}</Badge>
);

function Methods(props: { market: Market; onEdit: (m: Method) => void }) {
  const qc = useQueryClient();
  const { can } = useMembership();
  const key = tenantKey("shipping-methods", props.market.id);
  const methods = useShippingMethods(props.market.id);
  const modules = useModules();
  const switchedOff = (m: Method) =>
    m.active
      ? modules.data?.items.find((module) => module.services.includes(m.carrier) && !module.enabled)
      : undefined;
  const otherCurrency = (m: Method) =>
    m.active
      ? modules.data?.items.find(
          (module) =>
            module.key === "inpost" &&
            module.services.includes(m.carrier) &&
            !module.currencies.some((c) => c === props.market.currency),
        )
      : undefined;
  const stateOf = (m: Method) => {
    if (!m.active || switchedOff(m) || otherCurrency(m)) return "notOffered";
    if (modules.data || m.carrier === "personal_pickup") return "offered";
    return modules.isError ? "notKnown" : "loading";
  };
  const [deleting, setDeleting] = createSignal<Method>();
  const money = (n: number) => formatMoney(n, props.market.currency, locale());
  const fee = (n: number) => (n === 0 ? t("shipping.free") : money(n));
  const codFee = (m: Method) =>
    m.cod_fee_minor === 0 ? t("shipping.noFee") : `+${money(m.cod_fee_minor)}`;
  const cod = (m: Method) =>
    m.cod_fee_minor === 0
      ? t("shipping.codFree")
      : t("shipping.codFor", { amount: money(m.cod_fee_minor) });
  const name = (m: Method) => nameOf(m, props.market);
  const band = (over: number | undefined, upTo: number) => {
    const weight = kilograms(upTo, locale());
    return over === undefined
      ? t("shipping.upTo", { weight })
      : t("shipping.overUpTo", { over: kilograms(over, locale()), weight });
  };
  const Price = (props: { of: Method }) => (
    <>
      <Show
        when={props.of.weight_tiers.length}
        fallback={<span class="font-semibold text-heading">{fee(props.of.price_minor)}</span>}
      >
        <ul>
          <For each={props.of.weight_tiers}>
            {(tier, i) => (
              <li>
                <span class="block whitespace-nowrap text-muted-foreground @2xl:inline">
                  {band(props.of.weight_tiers[i() - 1]?.up_to_g, tier.up_to_g)}
                </span>{" "}
                <span class="font-semibold whitespace-nowrap text-heading">
                  {fee(tier.price_minor)}
                </span>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <Show when={props.of.free_over_minor != null}>
        <p class="text-xs text-muted-foreground">
          {t("shipping.freeFrom", { amount: money(props.of.free_over_minor ?? 0) })}
        </p>
      </Show>
    </>
  );
  const wide = "hidden @2xl:table-cell";
  const remove = createMutation(() => ({
    mutationFn: (id: string) =>
      unwrap(
        api.DELETE("/admin/v1/shipping-methods/{id}", {
          params: { header: tenantHeader(), path: { id } },
        }),
      ),
    onSuccess: async () => {
      await qc.invalidateQueries({ queryKey: key });
      done(t("common.deleted"));
    },
    onSettled: () => setDeleting(undefined),
  }));
  return (
    <>
      <div class="mb-4 empty:hidden">
        <ApiProblem error={remove.error} />
      </div>
      <Show when={modules.isError && !modules.data}>
        <Alert
          class="mb-4"
          tone="warning"
          live
          actions={<Button onClick={() => modules.refetch()}>{t("common.retry")}</Button>}
        >
          {t("modules.notRead")}
        </Alert>
      </Show>
      <QueryState query={methods}>
        {(data) => (
          <Show
            when={data.items.length}
            fallback={
              <EmptyState
                icon="package"
                title={t("shipping.empty")}
                description={t("shipping.emptyDesc")}
              />
            }
          >
            <Card padding="none">
              <table class={tableClass}>
                <thead>
                  <tr>
                    <Th>{t("shipping.method")}</Th>
                    <Th class={wide}>{t("shipping.state")}</Th>
                    <Th class={`text-right ${wide}`}>{t("shipping.cod")}</Th>
                    <Th class={`text-right ${wide}`}>{t("shipping.price")}</Th>
                    <Show when={can("admin")}>
                      <Th srOnly>{t("common.actions")}</Th>
                    </Show>
                  </tr>
                </thead>
                <tbody>
                  <For each={data.items}>
                    {(m) => (
                      <>
                        <tr class="relative hover:bg-subtle">
                          <td class={tdClass}>
                            <Show
                              when={can("admin")}
                              fallback={<span class="font-semibold text-heading">{name(m)}</span>}
                            >
                              <RowButton onClick={() => props.onEdit(m)}>{name(m)}</RowButton>
                            </Show>
                            <p class="text-xs text-muted-foreground">
                              {t(`carriers.${m.carrier}`)}
                            </p>
                            <Show when={switchedOff(m)}>
                              {(module) => (
                                <p class="mt-1 text-sm text-warning-700">
                                  {t("modules.methodOff", { carrier: moduleName(module()) })}{" "}
                                  <A
                                    class={`relative z-10 ${linkClass}`}
                                    href={`/settings/modules#module-${module().key}`}
                                  >
                                    {t("modules.toCarrier", { carrier: moduleName(module()) })}
                                  </A>
                                </p>
                              )}
                            </Show>
                            <Show when={otherCurrency(m)}>
                              {(module) => (
                                <p class="mt-1 text-sm text-warning-700">
                                  {t("modules.methodCurrency", {
                                    carrier: moduleName(module()),
                                    currency: module().currencies.join(", "),
                                  })}
                                </p>
                              )}
                            </Show>
                            <div class="figures mt-1 @2xl:hidden">
                              <Price of={m} />
                            </div>
                            <div class="mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground @2xl:hidden">
                              <State of={stateOf(m)} />
                              <span class="figures">
                                {m.cod_allowed ? cod(m) : t("shipping.codUnavailable")}
                              </span>
                            </div>
                          </td>
                          <td class={`${tdClass} ${wide}`}>
                            <State of={stateOf(m)} />
                          </td>
                          <td class={`${tdClass} figures text-right ${wide}`}>
                            {m.cod_allowed ? codFee(m) : t("shipping.noCod")}
                          </td>
                          <td class={`${tdClass} figures text-right ${wide}`}>
                            <Price of={m} />
                          </td>
                          <Show when={can("admin")}>
                            <td class={`${tdClass} text-right`}>
                              <RowMenu
                                name={name(m)}
                                items={[
                                  {
                                    label: t("common.edit"),
                                    icon: "pencil",
                                    onSelect: () => props.onEdit(m),
                                  },
                                  {
                                    label: t("common.delete"),
                                    icon: "remove",
                                    danger: true,
                                    separatorBefore: true,
                                    onSelect: () => setDeleting(m),
                                  },
                                ]}
                              />
                            </td>
                          </Show>
                        </tr>
                        <Show when={recordingUnconfirmed(m) && data.counter_recording}>
                          {(register) => (
                            <tr>
                              <td class={tdClass} colSpan={can("admin") ? 5 : 4}>
                                <Alert
                                  tone="turn"
                                  title={t("shipping.recordingTitle")}
                                  actions={
                                    <Show when={can("admin")}>
                                      <Button
                                        aria-label={`${t("shipping.confirmRecording")}: ${name(m)}`}
                                        onClick={() => props.onEdit(m)}
                                      >
                                        {t("shipping.confirmRecording")}
                                      </Button>
                                    </Show>
                                  }
                                >
                                  {t(`shipping.recording_${register()}`)}
                                </Alert>
                              </td>
                            </tr>
                          )}
                        </Show>
                      </>
                    )}
                  </For>
                </tbody>
              </table>
            </Card>
          </Show>
        )}
      </QueryState>
      <ConfirmDialog
        open={deleting() !== undefined}
        onOpenChange={(open) => {
          if (!open && !remove.isPending) setDeleting(undefined);
        }}
        title={t("shipping.deleteTitle", { name: deleting() ? name(deleting() as Method) : "" })}
        description={t("shipping.deleteDesc")}
        confirmLabel={t("common.delete")}
        cancelLabel={t("common.cancel")}
        danger
        pending={remove.isPending}
        onConfirm={() => {
          const method = deleting();
          if (method) remove.mutate(method.id);
        }}
      />
    </>
  );
}

function MethodDialog(props: { market: Market; target: Target; onClose: () => void }) {
  const qc = useQueryClient();
  const { market, target } = props;
  const formId = createUniqueId();
  const [form, setForm] = createSignal(shippingForm(target === "new" ? undefined : target));
  const [invalid, setInvalid] = createSignal(false);
  const [unconfirmed, setUnconfirmed] = createSignal(false);
  const methods = useShippingMethods(market.id);
  const ask = () => recordingAsk(form(), target === "new" ? undefined : target);
  const register = () => (ask() && methods.data?.counter_recording) || undefined;
  const set = (patch: Partial<ShippingForm>) => setForm({ ...form(), ...patch });
  const setTier = (index: number, patch: Partial<ShippingForm["tiers"][number]>) =>
    set({ tiers: form().tiers.map((r, i) => (i === index ? { ...r, ...patch } : r)) });
  const priceLabel = (label: string) => `${label} (${market.currency})`;
  const key = submission();
  const save = createMutation(() => ({
    mutationFn: (body: Schemas["ShippingMethodInput"]) =>
      target === "new"
        ? unwrap(
            api.POST("/admin/v1/shipping-methods", { params: { header: key.header(body) }, body }),
          )
        : unwrap(
            api.PUT("/admin/v1/shipping-methods/{id}", {
              params: { header: tenantHeader(), path: { id: target.id } },
              body,
            }),
          ),
    onSuccess: async () => {
      key.done();
      props.onClose();
      await qc.invalidateQueries({ queryKey: tenantKey("shipping-methods", market.id) });
      done(t("common.saved"));
    },
  }));
  return (
    <Dialog
      open
      onOpenChange={(open) => !open && !save.isPending && props.onClose()}
      title={target === "new" ? t("shipping.new") : nameOf(target, market)}
      footer={
        <>
          <Button onClick={() => props.onClose()}>{t("common.cancel")}</Button>
          <Button type="submit" form={formId} variant="confirm" loading={save.isPending}>
            {t("common.save")}
          </Button>
        </>
      }
    >
      <form
        id={formId}
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          const body = shippingInput(form(), market.id);
          setInvalid(!body);
          setUnconfirmed(Boolean(register()) && ask() === "required" && !form().recorded);
          if (body && !unconfirmed()) save.mutate(body);
        }}
      >
        <fieldset disabled={save.isPending} class="flex flex-col gap-4">
          <SelectField
            label={t("shipping.carrier")}
            value={form().carrier}
            options={carriers.map((value) => ({ value, label: t(`carriers.${value}`) }))}
            onChange={(value) => {
              const carrier = carriers.find((c) => c === value);
              if (carrier) set({ carrier });
            }}
          />
          <div class="flex flex-col gap-2">
            <TranslationFields
              label={t("checkout.name")}
              values={form().names}
              onChange={(names) => set({ names })}
            />
            <p class="text-sm text-muted-foreground">{t("shipping.nameHint")}</p>
          </div>
          <div class="grid gap-4 sm:grid-cols-2">
            <TextField
              label={priceLabel(t("shipping.price"))}
              description={form().tiers.length ? t("shipping.priceByWeight") : undefined}
              value={form().price}
              inputMode="decimal"
              onChange={(price) => set({ price })}
            />
            <TextField
              label={priceLabel(t("shipping.freeOver"))}
              description={t("shipping.freeHint")}
              value={form().freeOver}
              inputMode="decimal"
              onChange={(freeOver) => set({ freeOver })}
            />
          </div>
          <div class="grid gap-x-4 gap-y-1 sm:grid-cols-2">
            <TextField
              label={t("shipping.deliveryFrom")}
              value={form().deliveryFrom}
              inputMode="numeric"
              onChange={(deliveryFrom) => set({ deliveryFrom })}
            />
            <TextField
              label={t("shipping.deliveryTo")}
              value={form().deliveryTo}
              inputMode="numeric"
              onChange={(deliveryTo) => set({ deliveryTo })}
            />
            <p class="text-sm text-muted-foreground sm:col-span-2">{t("shipping.deliveryHint")}</p>
          </div>
          <Checkbox
            label={t("shipping.codAllowed")}
            checked={form().cod}
            onChange={(on) => set({ cod: on })}
          />
          <Show when={form().cod}>
            <TextField
              label={priceLabel(t("shipping.codFee"))}
              value={form().codFee}
              inputMode="decimal"
              onChange={(codFee) => set({ codFee })}
            />
          </Show>
          <Checkbox
            label={t("shipping.active")}
            checked={form().active}
            onChange={(active) => set({ active })}
          />
          <Show when={register()}>
            {(register) => (
              <Alert tone="turn" title={t("shipping.recordingTitle")} live>
                <p>{t(`shipping.recording_${register()}`)}</p>
                <Checkbox
                  class="mt-3"
                  label={t(`shipping.recorded_${register()}`)}
                  checked={form().recorded}
                  onChange={(recorded) => {
                    set({ recorded });
                    setUnconfirmed(false);
                  }}
                />
              </Alert>
            )}
          </Show>
          <Collapse summary={t("shipping.byWeight")} open={form().tiers.length > 0}>
            <div class="flex flex-col gap-3">
              <p class="text-sm text-muted-foreground">{t("shipping.tierHint")}</p>
              <Index each={form().tiers}>
                {(row, index) => (
                  <div class="flex items-end gap-2">
                    <TextField
                      class="min-w-0 flex-1"
                      label={t("shipping.weight")}
                      value={row().kg}
                      inputMode="decimal"
                      onChange={(kg) => setTier(index, { kg })}
                    />
                    <TextField
                      class="min-w-0 flex-1"
                      label={priceLabel(t("shipping.price"))}
                      value={row().price}
                      inputMode="decimal"
                      onChange={(price) => setTier(index, { price })}
                    />
                    <Button
                      category="tertiary"
                      iconOnly
                      icon="remove"
                      aria-label={t("common.remove")}
                      onClick={() => set({ tiers: form().tiers.filter((_, i) => i !== index) })}
                    />
                  </div>
                )}
              </Index>
              <Button
                class="self-start"
                icon="plus"
                onClick={() => set({ tiers: [...form().tiers, { kg: "", price: "" }] })}
              >
                {t("shipping.addTier")}
              </Button>
            </div>
          </Collapse>
          <Collapse summary={t("shipping.more")}>
            <div class="flex flex-col gap-4">
              <TranslationFields
                label={t("shipping.description")}
                values={form().descriptions}
                onChange={(descriptions) => set({ descriptions })}
              />
              <TextField
                label={t("payments.position")}
                description={t("payments.positionHint")}
                value={form().position}
                inputMode="numeric"
                onChange={(position) => set({ position })}
              />
            </div>
          </Collapse>
          <Show when={invalid()}>
            <Alert tone="error">{t("shipping.invalid")}</Alert>
          </Show>
          <Show when={unconfirmed() && register()}>
            <Alert tone="error">{t("shipping.confirmRecordingFirst")}</Alert>
          </Show>
          <ApiProblem error={save.error} />
        </fieldset>
      </form>
    </Dialog>
  );
}
