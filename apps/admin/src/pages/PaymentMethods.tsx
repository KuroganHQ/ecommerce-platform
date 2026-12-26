import {
  Alert,
  Badge,
  Button,
  Card,
  Checkbox,
  Collapse,
  ConfirmDialog,
  linkClass,
  SelectField,
  showToast,
  TextField,
  Toggle,
  type Tone,
} from "@platform/ui";
import { A, useSearchParams } from "@solidjs/router";
import { createMutation, createQuery, useIsMutating, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, type JSX, onMount, Show } from "solid-js";
import { ApiProblem, MarketSettings, TranslationFields } from "../components/CheckoutSettings.tsx";
import { PageHeader, QueryState, showSection } from "../components/Page.tsx";
import { errorMessage, formatDateTime, locale, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { useStripe } from "../lib/modules.ts";
import {
  fromMinutes,
  leftWithout,
  spacedIban,
  type TimeToPay,
  toMinutes,
  toPosition,
} from "../lib/payment-form.ts";
import { useShippingMethods } from "../lib/queries.ts";
import { cleanTranslations } from "../lib/shipping-form.ts";

type Market = Schemas["Market"];
type Method = Schemas["PaymentMethod"];
type MethodPatch = Schemas["PaymentMethodInput"];

const saved = () => showToast({ title: t("common.saved"), closeLabel: t("common.close") });

export default function PaymentMethods() {
  const { can } = useMembership();
  return (
    <div class="max-w-4xl">
      <PageHeader title={t("payments.title")} description={t("payments.description")} />
      <Show when={!can("admin")}>
        <Alert tone="info" class="mb-4">
          {t("payments.adminOnly")}
        </Alert>
      </Show>
      <MarketSettings>
        {(market) => (
          <div class="grid gap-4">
            <Methods market={market} editable={can("admin")} />
            <Card
              labelledBy="payment-accounts"
              padding="none"
              title={t("payments.accounts")}
              description={t("payments.accountsDesc")}
            >
              <ul class="divide-y divide-border">
                <BankAccountRow market={market} editable={can("admin")} />
                <StripeRow editable={can("admin")} />
              </ul>
            </Card>
          </div>
        )}
      </MarketSettings>
    </div>
  );
}

function Row(props: {
  id?: string;
  name: string;
  badge: { tone: Tone; label: string };
  action?: JSX.Element;
  children: JSX.Element;
}) {
  return (
    <li id={props.id} class="flex flex-col gap-1 px-4 sm:px-5 py-3">
      <div class="flex min-h-control items-center justify-between gap-3">
        <div class="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
          <h3 class="text-sm font-semibold text-heading">{props.name}</h3>
          <Badge tone={props.badge.tone}>{props.badge.label}</Badge>
        </div>
        {props.action}
      </div>
      {props.children}
    </li>
  );
}

const Fold = (props: { label: string; of: string; open?: boolean; children: JSX.Element }) => (
  <Collapse
    open={props.open}
    summary={
      <span class="font-normal text-muted-foreground">
        {props.label}
        <span class="sr-only">: {props.of}</span>
      </span>
    }
  >
    <div class="pt-1 pb-2">{props.children}</div>
  </Collapse>
);

const testCards = (mode: Schemas["StripeStatus"]["mode"]) =>
  mode === "simulator" || mode === "test";

function Methods(props: { market: Market; editable: boolean }) {
  const query = createQuery(() => ({
    queryKey: tenantKey("payment-methods", props.market.id),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/markets/{id}/payment-methods", {
          params: { header: tenantHeader(), path: { id: props.market.id } },
        }),
      ),
  }));
  const stripe = useStripe();
  const shipping = useShippingMethods(props.market.id);
  /** Checkout offers cash on delivery only with a shipping method that allows it. */
  const problem = (m: Method) => {
    if (!m.available) return m.unavailable_reason ?? "not_configured";
    const noCod = shipping.data?.items.every((s) => !s.active || !s.cod_allowed);
    return m.kind === "cod" && noCod ? "no_cod_shipping" : undefined;
  };
  const kinds = () => query.data?.items.map((m) => m.kind) ?? [];
  const method = (kind: Method["kind"]) => query.data?.items.find((m) => m.kind === kind);
  const simulated = (kind: Method["kind"]) => kind === "stripe" && testCards(stripe.data?.mode);
  const loaded = () => !stripe.isPending && !shipping.isPending;
  const offered = () =>
    (query.data?.items ?? []).map((m) => ({
      kind: m.kind,
      offered: m.enabled && !problem(m),
      test: m.kind === "fake" || simulated(m.kind),
      checked: !(m.kind === "stripe" ? stripe : m.kind === "cod" ? shipping : query).isError,
    }));
  const offers = (kind: Method["kind"]) => offered().some((m) => m.kind === kind && m.offered);
  const simulatedCards = () => simulated("stripe") && offers("stripe");
  return (
    <>
      <Show when={simulatedCards() || offers("fake")}>
        <Alert tone="warning" title={t("payments.simulatedTitle", { market: props.market.name })}>
          <Show when={simulatedCards()}>
            <p>
              {t("payments.simulatedCards")}{" "}
              <button type="button" class={linkClass} onClick={() => showSection("card-processor")}>
                {t("payments.toStripe")}
              </button>
            </p>
          </Show>
          <Show when={offers("fake")}>
            <p>{t("payments.testOffered")}</p>
          </Show>
        </Alert>
      </Show>
      <Card
        labelledBy="payment-methods"
        padding="none"
        title={t("payments.methods")}
        description={t("payments.methodsDesc")}
      >
        <Show
          when={!query.isError && query.data}
          fallback={<QueryState query={query}>{() => null}</QueryState>}
        >
          <ul class="divide-y divide-border">
            <For each={kinds()}>
              {(kind) => (
                <Show when={method(kind)}>
                  {(m) => (
                    <MethodRow
                      method={m()}
                      editable={props.editable}
                      problem={problem(m())}
                      testMode={simulated(kind)}
                      market={props.market.name}
                      ready={loaded()}
                      leaves={leftWithout(kind, offered())}
                    />
                  )}
                </Show>
              )}
            </For>
          </ul>
        </Show>
      </Card>
    </>
  );
}

const LAST = {
  nothing: "payments.lastNothing",
  test: "payments.lastTest",
  unknown: "payments.lastUnknown",
} as const;

const FIX = {
  not_configured: undefined,
  no_bank_account: "receiving-account",
  stripe_onboarding: "card-processor",
  no_cod_shipping: undefined,
  payu_off: undefined,
  payu_currency: undefined,
  tatrapay_off: undefined,
  tatrapay_currency: undefined,
  paypal_off: undefined,
  paypal_currency: undefined,
  besteron_off: undefined,
  besteron_currency: undefined,
  gopay_off: undefined,
  gopay_currency: undefined,
} as const;

function Unavailable(props: { reason: string; marketId: string }) {
  const reason = () =>
    (Object.keys(FIX) as (keyof typeof FIX)[]).find((r) => r === props.reason) ?? "not_configured";
  return (
    <p class="text-sm text-warning-700">
      {t(`pay.unavailable_${reason()}`)}{" "}
      <Show when={FIX[reason()]}>
        {(id) => (
          <button type="button" class={linkClass} onClick={() => showSection(id())}>
            {t("payments.toAccount")}
          </button>
        )}
      </Show>
      <Show when={/^(payu|tatrapay|paypal|besteron|gopay)_/.test(reason())}>
        <A class={linkClass} href="/settings/modules">
          {t("payments.toModules")}
        </A>
      </Show>
      <Show when={reason() === "no_cod_shipping"}>
        <A class={linkClass} href={`/settings/shipping?market=${props.marketId}`}>
          {t("payments.toShipping")}
        </A>
      </Show>
    </p>
  );
}

function MethodRow(props: {
  method: Method;
  editable: boolean;
  problem: string | undefined;
  testMode: boolean;
  market: string;
  ready: boolean;
  leaves: ReturnType<typeof leftWithout>;
}) {
  const qc = useQueryClient();
  const kind = props.method.kind;
  const name = t(`paymentKinds.${kind}`);
  const marketId = props.method.market_id;
  const change = (patch: MethodPatch) =>
    unwrap(
      api.PUT("/admin/v1/markets/{id}/payment-methods/{kind}", {
        params: { header: tenantHeader(), path: { id: marketId, kind } },
        body: patch,
      }),
    );
  const modules = tenantKey("modules");
  const refresh = () => {
    void qc.invalidateQueries({ queryKey: modules });
    return qc.invalidateQueries({ queryKey: tenantKey("payment-methods", marketId) });
  };
  const switching = () => tenantKey("payment-method-switch", marketId);
  const saving = useIsMutating(() => ({ mutationKey: switching() }));
  const flip = createMutation(() => ({
    mutationKey: switching(),
    scope: { id: `payment-method-${marketId}-${kind}` },
    mutationFn: (enabled: boolean) => change({ enabled }),
    onSuccess: (_, on) =>
      showToast({
        title: t(on ? "payments.switchedOn" : "payments.switchedOff", { method: name }),
        closeLabel: t("common.close"),
      }),
    onError: (err) =>
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") }),
    onSettled: refresh,
  }));
  const edit = createMutation(() => ({
    mutationFn: change,
    onSuccess: saved,
    onSettled: refresh,
  }));
  const [asking, setAsking] = createSignal<typeof props.leaves>();
  const enabled = () => (flip.isPending ? flip.variables : props.method.enabled);
  const badge = (): { tone: Tone; label: string } => {
    if (!enabled()) return { tone: "neutral", label: t("payments.off") };
    if (props.problem) return { tone: "warning", label: t("payments.notOffered") };
    if (kind === "fake") return { tone: "warning", label: t("payments.testVisible") };
    return props.testMode
      ? { tone: "warning", label: t("payments.testMode") }
      : { tone: "success", label: t("payments.on") };
  };
  const shownAs = () => props.method.name_i18n[locale()];
  return (
    <Row
      name={name}
      badge={badge()}
      action={
        <Toggle
          hideLabel
          label={t("payments.offer", { method: name })}
          checked={enabled()}
          disabled={!props.editable || !props.ready || (saving() > 0 && !flip.isPending)}
          onChange={(on) => {
            if (!on && props.leaves) setAsking(props.leaves);
            else flip.mutate(on);
          }}
        />
      }
    >
      <p class="text-sm text-muted-foreground">
        {t(props.testMode ? "payments.about_simulated" : `payments.about_${kind}`)}
        <Show when={shownAs()}>{(label) => ` ${t("payments.shownAs", { name: label() })}`}</Show>
      </p>
      <Show when={props.problem}>
        {(reason) => <Unavailable reason={reason()} marketId={marketId} />}
      </Show>
      <Fold label={t(props.editable ? "payments.change" : "payments.show")} of={name}>
        <MethodForm
          method={props.method}
          editable={props.editable}
          pending={edit.isPending}
          error={edit.error}
          onSave={(patch, done) => edit.mutate(patch, { onSuccess: done })}
        />
      </Fold>
      <ConfirmDialog
        open={asking() !== undefined}
        onOpenChange={(open) => !open && setAsking(undefined)}
        title={t("payments.lastTitle", { method: name, market: props.market })}
        description={t(LAST[asking() ?? "nothing"])}
        confirmLabel={t("payments.switchOff")}
        cancelLabel={t("common.cancel")}
        danger
        onConfirm={() => {
          setAsking(undefined);
          flip.mutate(false);
        }}
      />
    </Row>
  );
}

/** Holds only what the person changed: the rest shows, and stays, as it is stored. */
function MethodForm(props: {
  method: Method;
  editable: boolean;
  pending: boolean;
  error: unknown;
  onSave: (patch: MethodPatch, done: () => void) => void;
}) {
  const usual: TimeToPay =
    props.method.kind === "bank_transfer"
      ? { count: "7", unit: "days" }
      : { count: "1", unit: "hours" };
  const [edits, setEdits] = createSignal<{
    names?: Record<string, string>;
    time?: TimeToPay;
    position?: string;
  }>({});
  const names = () => ({ ...props.method.name_i18n, ...edits().names });
  const time = () =>
    edits().time ??
    (props.method.timeout_minutes == null
      ? { count: "", unit: usual.unit }
      : fromMinutes(props.method.timeout_minutes));
  const position = () => edits().position ?? String(props.method.position);
  const setTime = (time: TimeToPay) => setEdits({ ...edits(), time });
  const [invalid, setInvalid] = createSignal<"time" | "position">();
  const timed = props.method.kind !== "cod";
  return (
    <form
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        const changed = edits();
        const minutes = changed.time && toMinutes(changed.time);
        const place = changed.position === undefined ? undefined : toPosition(changed.position);
        if (changed.time && minutes === undefined) setInvalid("time");
        else if (changed.position !== undefined && place === undefined) setInvalid("position");
        else {
          setInvalid(undefined);
          props.onSave(
            {
              name_i18n: changed.names && cleanTranslations(names()),
              timeout_minutes: minutes,
              position: place,
            },
            () => setEdits({}),
          );
        }
      }}
    >
      <fieldset disabled={props.pending || !props.editable} class="flex flex-col gap-4">
        <legend class="sr-only">{t(`paymentKinds.${props.method.kind}`)}</legend>
        <TranslationFields
          label={t("payments.nameOverride")}
          values={names()}
          onChange={(all) => {
            const stored = names();
            const changed = Object.entries(all).filter(([l, name]) => name !== (stored[l] ?? ""));
            setEdits({
              ...edits(),
              names: { ...edits().names, ...Object.fromEntries(changed) },
            });
          }}
        />
        <Show when={timed}>
          <div class="flex flex-col gap-2">
            <div class="flex items-end gap-2">
              <TextField
                class="w-32"
                label={t("payments.timeout")}
                value={time().count}
                placeholder={usual.count}
                inputMode="numeric"
                inputClass="figures"
                maxLength={5}
                onChange={(count) => setTime({ ...time(), count })}
              />
              <SelectField
                class="w-32"
                hideLabel
                label={`${t("payments.timeout")}: ${t("payments.unit")}`}
                value={time().unit}
                options={(["minutes", "hours", "days"] as const).map((unit) => ({
                  value: unit,
                  label: t(`payments.unit_${unit}`),
                }))}
                onChange={(v) => {
                  const unit = (["minutes", "hours", "days"] as const).find((u) => u === v);
                  if (unit) setTime({ ...time(), unit });
                }}
              />
            </div>
            <p class="text-sm text-muted-foreground">
              {t(
                props.method.kind === "bank_transfer"
                  ? "payments.timeoutHint_bank"
                  : "payments.timeoutHint",
              )}
            </p>
          </div>
        </Show>
        <TextField
          class="max-w-66"
          label={t("payments.position")}
          description={t("payments.positionHint")}
          value={position()}
          inputMode="numeric"
          maxLength={5}
          onChange={(position) => setEdits({ ...edits(), position })}
        />
        <Show when={invalid()}>
          {(what) => <Alert tone="error">{t(`payments.invalid_${what()}`)}</Alert>}
        </Show>
        <ApiProblem error={props.error} />
        <Show when={props.editable}>
          <Button
            class="self-start"
            type="submit"
            variant="confirm"
            loading={props.pending}
            disabled={!Object.keys(edits()).length}
          >
            {t("common.save")}
          </Button>
        </Show>
      </fieldset>
    </form>
  );
}

/** The market's receiving account for bank transfers (A25). */
function BankAccountRow(props: { market: Market; editable: boolean }) {
  const qc = useQueryClient();
  const key = () => tenantKey("bank-account", props.market.id);
  const query = createQuery(() => ({
    queryKey: key(),
    queryFn: async () => {
      try {
        return await unwrap(
          api.GET("/admin/v1/markets/{id}/bank-account", {
            params: { header: tenantHeader(), path: { id: props.market.id } },
          }),
        );
      } catch (e) {
        if (e instanceof ApiError && e.status === 404) return null;
        throw e;
      }
    },
  }));
  const name = () => `${t("pay.bankAccount")} (${props.market.currency})`;
  const account = () => query.data ?? undefined;
  return (
    <Row
      id="receiving-account"
      name={name()}
      badge={
        account()
          ? { tone: "success", label: t("payments.accountSet") }
          : { tone: "neutral", label: t("payments.accountMissing") }
      }
    >
      <Show when={query.isSuccess} fallback={<QueryState query={query}>{() => null}</QueryState>}>
        <Show
          when={account()}
          fallback={<p class="text-sm text-muted-foreground">{t("pay.bankAccountDesc")}</p>}
        >
          {(a) => (
            <>
              <p class="figures text-sm wrap-anywhere">
                {[spacedIban(a().iban), a().bic, a().account_name].filter(Boolean).join(" · ")}
              </p>
              <p class="text-sm text-muted-foreground">
                {a().fio_connected ? t("payments.fioOn") : t("payments.fioOff")}
                <Show when={a().fio_synced_at}>
                  {(at) => ` ${t("pay.fioSynced", { at: formatDateTime(at()) })}`}
                </Show>
              </p>
            </>
          )}
        </Show>
        <Show when={props.editable}>
          <Fold label={t(account() ? "payments.changeAccount" : "payments.addAccount")} of={name()}>
            <BankAccountForm
              market={props.market}
              current={account()}
              onReplaced={() => void qc.invalidateQueries({ queryKey: key() })}
              onSaved={(a) => {
                qc.setQueryData(key(), a);
                void qc.invalidateQueries({ queryKey: tenantKey("bank-accounts") });
                void qc.invalidateQueries({ queryKey: tenantKey("modules") });
                void qc.invalidateQueries({
                  queryKey: tenantKey("payment-methods", props.market.id),
                });
                saved();
              }}
            />
          </Fold>
        </Show>
      </Show>
    </Row>
  );
}

function BankAccountForm(props: {
  market: Market;
  current: Schemas["BankAccount"] | undefined;
  onSaved: (a: Schemas["BankAccount"]) => void;
  onReplaced: () => void;
}) {
  const [edits, setEdits] = createSignal<Schemas["BankAccountInput"]>({});
  /** The first edit names the account the person is looking at. */
  const set = (edit: Schemas["BankAccountInput"]) =>
    setEdits({ account_id: props.current?.id, ...edits(), ...edit });
  const replaced = (e: unknown) => e instanceof ApiError && e.code === "bank_account_changed";
  const save = createMutation(() => ({
    mutationFn: (body: Schemas["BankAccountInput"]) =>
      unwrap(
        api.PUT("/admin/v1/markets/{id}/bank-account", {
          params: { header: tenantHeader(), path: { id: props.market.id } },
          body,
        }),
      ),
    onSuccess: (account) => {
      props.onSaved(account);
      setEdits({});
    },
    onError: (e) => {
      if (!replaced(e)) return;
      setEdits({});
      props.onReplaced();
    },
  }));
  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        const { bic, fio_token, ...rest } = edits();
        save.mutate({
          ...rest,
          bic: bic == null ? bic : bic.trim() || null,
          fio_token: fio_token?.trim() || undefined,
        });
      }}
    >
      <fieldset disabled={save.isPending} class="flex flex-col gap-4">
        <legend class="sr-only">
          {t("pay.bankAccount")} ({props.market.currency})
        </legend>
        <Show when={props.current}>
          <Alert tone="info">{t("pay.ibanChange")}</Alert>
        </Show>
        <TextField
          label={t("pay.iban")}
          required
          value={edits().iban ?? props.current?.iban ?? ""}
          onChange={(iban) => set({ iban })}
        />
        <div class="grid gap-4 @2xl:grid-cols-2">
          <TextField
            label={t("pay.accountName")}
            required
            value={edits().account_name ?? props.current?.account_name ?? ""}
            onChange={(account_name) => set({ account_name })}
          />
          <TextField
            label={t("pay.bic")}
            value={edits().bic ?? props.current?.bic ?? ""}
            onChange={(bic) => set({ bic })}
          />
        </div>
        <TextField
          label={t(props.current?.fio_connected ? "payments.fioReplace" : "pay.fioToken")}
          description={t("pay.fioTokenHint")}
          type="password"
          autocomplete="off"
          value={edits().fio_token ?? ""}
          onChange={(fio_token) => set({ fio_token })}
        />
        <Show when={props.current?.fio_connected}>
          <Checkbox
            label={t("pay.clearFio")}
            checked={edits().clear_fio_token ?? false}
            onChange={(clear_fio_token) => set({ clear_fio_token })}
          />
        </Show>
        <Show when={replaced(save.error)} fallback={<ApiProblem error={save.error} />}>
          <Alert tone="error">{errorMessage(save.error)}</Alert>
        </Show>
        <Button
          class="self-start"
          type="submit"
          variant="confirm"
          loading={save.isPending}
          disabled={!Object.keys(edits()).length}
        >
          {t("pay.saveAccount")}
        </Button>
      </fieldset>
    </form>
  );
}

/** Stripe Connect (WP11): the shop's connected account, onboarding and capabilities. */
function StripeRow(props: { editable: boolean }) {
  const qc = useQueryClient();
  // A function: the tenant may be chosen after the first render (keys must follow it).
  const key = () => tenantKey("stripe");
  const reload = () => {
    void qc.invalidateQueries({ queryKey: key() });
    void qc.invalidateQueries({ queryKey: tenantKey("modules") });
  };
  const [params, setParams] = useSearchParams();
  const status = useStripe();
  const onboard = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.POST("/admin/v1/payments/stripe/onboarding", { params: { header: tenantHeader() } }),
      ),
    onSuccess: (link) => {
      // Stripe-hosted onboarding (or, in simulator mode, this page again).
      if (new URL(link.url, location.href).origin === location.origin) {
        reload();
        showToast({ title: t("pay.simulated"), closeLabel: t("common.close") });
      } else location.assign(link.url);
    },
  }));
  const refresh = createMutation(() => ({
    mutationFn: () =>
      unwrap(api.POST("/admin/v1/payments/stripe/refresh", { params: { header: tenantHeader() } })),
    onSuccess: (data) => {
      qc.setQueryData(key(), data);
      void qc.invalidateQueries({ queryKey: tenantKey("modules") });
    },
  }));
  const simulate = createMutation(() => ({
    mutationFn: (enabled: boolean) =>
      unwrap(
        api.POST("/admin/v1/payments/stripe/simulate", {
          params: { header: tenantHeader() },
          body: { enabled },
        }),
      ),
    onSuccess: () => {
      showToast({ title: t("pay.simulated"), closeLabel: t("common.close") });
      setTimeout(reload, 3000);
    },
  }));
  // Back from Stripe-hosted onboarding: read the account state once.
  onMount(() => {
    if (params.stripe === "return" || params.stripe === "refresh") {
      setParams({ stripe: undefined }, { replace: true });
      refresh.mutate();
    }
  });
  const account = () => status.data?.account ?? undefined;
  const badge = (): { tone: Tone; label: string } => {
    const a = account();
    if (!status.data?.mode) return { tone: "neutral", label: t("payments.accountMissing") };
    if (!a) return { tone: "neutral", label: t("pay.stripeNotConnected") };
    if (!a.ready) return { tone: "turn", label: t("pay.stripeNotReady") };
    return testCards(status.data.mode)
      ? { tone: "warning", label: t("payments.testMode") }
      : { tone: "success", label: t("pay.stripeReady") };
  };
  const explanation = () => {
    if (!status.data?.mode) return t("pay.stripeNotConfigured");
    if (!account()) return t("pay.stripeNoAccount");
    if (status.data.mode === "simulator") return t("pay.stripeSimulator");
    if (account()?.ready && status.data.mode === "test") return t("pay.stripeTest");
    return t(account()?.ready ? "pay.stripeReadyDesc" : "pay.stripeNotReadyDesc");
  };
  const cardState = (state: string) => {
    const known = (["active", "pending", "inactive"] as const).find((s) => s === state);
    return known ? t(`pay.cards_${known}`) : state;
  };
  return (
    <Row
      id="card-processor"
      name={t("pay.stripeTitle")}
      badge={status.isSuccess ? badge() : { tone: "neutral", label: "…" }}
      action={
        <Show when={props.editable && status.data?.mode && !account()?.ready}>
          <Button size="small" loading={onboard.isPending} onClick={() => onboard.mutate()}>
            {account() ? t("pay.stripeContinue") : t("pay.stripeConnect")}
          </Button>
        </Show>
      }
    >
      <Show when={status.isSuccess} fallback={<QueryState query={status}>{() => null}</QueryState>}>
        <p class="text-sm text-muted-foreground">{explanation()}</p>
        <ApiProblem error={onboard.error ?? refresh.error ?? simulate.error} />
        <Show when={account()}>
          {(a) => (
            <Fold label={t("payments.showAccount")} of={t("pay.stripeTitle")}>
              <div class="flex flex-col items-start gap-4 text-sm">
                <dl class="grid grid-cols-[max-content_1fr] gap-x-4 gap-y-2 [&_dt]:text-muted-foreground">
                  <dt>{t("pay.stripeCards")}</dt>
                  <dd>{cardState(a().card_payments)}</dd>
                  <dt>{t("pay.stripeCharges")}</dt>
                  <dd>{a().charges_enabled ? t("common.yes") : t("common.no")}</dd>
                  <dt>{t("pay.stripeDetails")}</dt>
                  <dd>{a().details_submitted ? t("common.yes") : t("common.no")}</dd>
                  <Show when={a().disabled_reason}>
                    <dt>{t("pay.stripeDisabled")}</dt>
                    <dd class="font-mono text-xs break-all">{a().disabled_reason}</dd>
                  </Show>
                  <dt>{t("pay.stripeAccount")}</dt>
                  <dd class="font-mono text-xs break-all">{a().account_id}</dd>
                </dl>
                <Show when={props.editable && status.data?.mode !== "simulator"}>
                  <Button loading={refresh.isPending} onClick={() => refresh.mutate()}>
                    {t("pay.stripeRefresh")}
                  </Button>
                </Show>
                <Show when={props.editable && status.data?.mode === "simulator"}>
                  <Button loading={simulate.isPending} onClick={() => simulate.mutate(!a().ready)}>
                    {a().ready ? t("pay.simulateLoss") : t("pay.simulateRestore")}
                  </Button>
                </Show>
              </div>
            </Fold>
          )}
        </Show>
      </Show>
    </Row>
  );
}
