import {
  Alert,
  Badge,
  Button,
  Card,
  Checkbox,
  Collapse,
  linkClass,
  SelectField,
  showToast,
  TextField,
  Toggle,
  type Tone,
} from "@platform/ui";
import { useSearchParams } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, type JSX, onMount, Show } from "solid-js";
import { ApiProblem, MarketSettings, TranslationFields } from "../components/CheckoutSettings.tsx";
import { PageHeader, QueryState, showSection } from "../components/Page.tsx";
import { errorMessage, formatDateTime, locale, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { fromMinutes, spacedIban, type TimeToPay, toMinutes } from "../lib/payment-form.ts";
import { cleanTranslations } from "../lib/shipping-form.ts";

type Market = Schemas["Market"];
type Method = Schemas["PaymentMethod"];
type Details = Omit<Schemas["PaymentMethodInput"], "enabled">;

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
    <li id={props.id} class="flex flex-col gap-1 px-4 py-3">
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

const methodsQuery = (marketId: string) => ({
  queryKey: tenantKey("payment-methods", marketId),
  queryFn: () =>
    unwrap(
      api.GET("/admin/v1/markets/{id}/payment-methods", {
        params: { header: tenantHeader(), path: { id: marketId } },
      }),
    ),
});

function Methods(props: { market: Market; editable: boolean }) {
  const query = createQuery(() => methodsQuery(props.market.id));
  const kinds = () => query.data?.items.map((m) => m.kind) ?? [];
  const method = (kind: Method["kind"]) => query.data?.items.find((m) => m.kind === kind);
  return (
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
                {(m) => <MethodRow method={m()} editable={props.editable} />}
              </Show>
            )}
          </For>
        </ul>
      </Show>
    </Card>
  );
}

const FIX = {
  not_configured: undefined,
  no_bank_account: "receiving-account",
  stripe_onboarding: "card-processor",
} as const;

function Unavailable(props: { reason: string | null | undefined }) {
  const reason = () => (Object.keys(FIX) as (keyof typeof FIX)[]).find((r) => r === props.reason);
  const account = () => {
    const known = reason();
    return known && FIX[known];
  };
  return (
    <p class="text-sm text-warning-700">
      {t(`pay.unavailable_${reason() ?? "not_configured"}`)}{" "}
      <Show when={account()}>
        {(id) => (
          <button type="button" class={linkClass} onClick={() => showSection(id())}>
            {t("payments.toAccount")}
          </button>
        )}
      </Show>
    </p>
  );
}

function MethodRow(props: { method: Method; editable: boolean }) {
  const qc = useQueryClient();
  const kind = props.method.kind;
  const name = t(`paymentKinds.${kind}`);
  const marketId = props.method.market_id;
  /** The API replaces a method as a whole, so each save starts from what is stored now. */
  const change = async (patch: Partial<Schemas["PaymentMethodInput"]>) => {
    const stored = await qc.fetchQuery({ ...methodsQuery(marketId), staleTime: 0 });
    const { enabled, name_i18n, timeout_minutes, position } =
      stored.items.find((m) => m.kind === kind) ?? props.method;
    return unwrap(
      api.PUT("/admin/v1/markets/{id}/payment-methods/{kind}", {
        params: { header: tenantHeader(), path: { id: marketId, kind } },
        body: { enabled, name_i18n, timeout_minutes, position, ...patch },
      }),
    );
  };
  const oneByOne = {
    scope: { id: `payment-method-${marketId}-${kind}` },
    onSettled: () => qc.invalidateQueries({ queryKey: tenantKey("payment-methods", marketId) }),
  };
  const flip = createMutation(() => ({
    ...oneByOne,
    mutationFn: (enabled: boolean) => change({ enabled }),
    onSuccess: (_, on) =>
      showToast({
        title: t(on ? "payments.switchedOn" : "payments.switchedOff", { method: name }),
        closeLabel: t("common.close"),
      }),
    onError: (err) =>
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") }),
  }));
  const edit = createMutation(() => ({
    ...oneByOne,
    mutationFn: (details: Details) => change(details),
    onSuccess: saved,
  }));
  const enabled = () => (flip.isPending ? flip.variables : props.method.enabled);
  const badge = (): { tone: Tone; label: string } => {
    if (!enabled()) return { tone: "neutral", label: t("payments.off") };
    return props.method.available
      ? { tone: "success", label: t("payments.on") }
      : { tone: "warning", label: t("payments.notOffered") };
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
          disabled={!props.editable}
          onChange={(on) => flip.mutate(on)}
        />
      }
    >
      <p class="text-sm text-muted-foreground">
        {t(`payments.about_${kind}`)}
        <Show when={shownAs()}>{(label) => ` ${t("payments.shownAs", { name: label() })}`}</Show>
      </p>
      <Show when={!props.method.available}>
        <Unavailable reason={props.method.unavailable_reason} />
      </Show>
      <Show when={props.editable}>
        <Fold label={t("payments.change")} of={name}>
          <MethodForm
            method={props.method}
            pending={edit.isPending}
            error={edit.error}
            onSave={edit.mutate}
          />
        </Fold>
      </Show>
    </Row>
  );
}

function MethodForm(props: {
  method: Method;
  pending: boolean;
  error: unknown;
  onSave: (details: Details) => void;
}) {
  const [names, setNames] = createSignal({ ...props.method.name_i18n });
  const usual: TimeToPay =
    props.method.kind === "bank_transfer"
      ? { count: "7", unit: "days" }
      : { count: "1", unit: "hours" };
  const [time, setTime] = createSignal<TimeToPay>(
    props.method.timeout_minutes == null
      ? { count: "", unit: usual.unit }
      : fromMinutes(props.method.timeout_minutes),
  );
  const [position, setPosition] = createSignal(String(props.method.position));
  const [invalid, setInvalid] = createSignal<"time" | "position">();
  const timed = props.method.kind !== "cod";
  return (
    <form
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        const minutes = timed ? toMinutes(time()) : null;
        const place = position().trim();
        if (minutes === undefined) setInvalid("time");
        else if (!/^\d{1,4}$/.test(place)) setInvalid("position");
        else {
          setInvalid(undefined);
          props.onSave({
            name_i18n: cleanTranslations(names()),
            timeout_minutes: minutes,
            position: Number(place),
          });
        }
      }}
    >
      <fieldset disabled={props.pending} class="flex flex-col gap-4">
        <legend class="sr-only">{t(`paymentKinds.${props.method.kind}`)}</legend>
        <TranslationFields
          label={t("payments.nameOverride")}
          values={names()}
          onChange={setNames}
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
          maxLength={4}
          onChange={setPosition}
        />
        <Show when={invalid()}>
          {(what) => <Alert tone="error">{t(`payments.invalid_${what()}`)}</Alert>}
        </Show>
        <ApiProblem error={props.error} />
        <Button class="self-start" type="submit" variant="confirm" loading={props.pending}>
          {t("common.save")}
        </Button>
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
                {spacedIban(a().iban)} · {a().account_name}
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
              onSaved={(a) => {
                qc.setQueryData(key(), a);
                void qc.invalidateQueries({ queryKey: tenantKey("bank-accounts") });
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
}) {
  const [iban, setIban] = createSignal(props.current?.iban ?? "");
  const [bic, setBic] = createSignal(props.current?.bic ?? "");
  const [name, setName] = createSignal(props.current?.account_name ?? "");
  const [token, setToken] = createSignal("");
  const [clear, setClear] = createSignal(false);
  const save = createMutation(() => ({
    mutationFn: (body: Schemas["BankAccountInput"]) =>
      unwrap(
        api.PUT("/admin/v1/markets/{id}/bank-account", {
          params: { header: tenantHeader(), path: { id: props.market.id } },
          body,
        }),
      ),
    onSuccess: (account) => {
      setToken("");
      setClear(false);
      props.onSaved(account);
    },
  }));
  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        save.mutate({
          iban: iban(),
          bic: bic().trim() || null,
          account_name: name(),
          fio_token: token().trim() || null,
          clear_fio_token: clear(),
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
        <TextField label={t("pay.iban")} required value={iban()} onChange={setIban} />
        <div class="grid gap-4 @2xl:grid-cols-2">
          <TextField label={t("pay.accountName")} required value={name()} onChange={setName} />
          <TextField label={t("pay.bic")} value={bic()} onChange={setBic} />
        </div>
        <TextField
          label={t(props.current?.fio_connected ? "payments.fioReplace" : "pay.fioToken")}
          description={t("pay.fioTokenHint")}
          type="password"
          autocomplete="off"
          value={token()}
          onChange={setToken}
        />
        <Show when={props.current?.fio_connected}>
          <Checkbox label={t("pay.clearFio")} checked={clear()} onChange={setClear} />
        </Show>
        <ApiProblem error={save.error} />
        <Button class="self-start" type="submit" variant="confirm" loading={save.isPending}>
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
  const [params, setParams] = useSearchParams();
  const status = createQuery(() => ({
    queryKey: key(),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/payments/stripe", { params: { header: tenantHeader() } })),
  }));
  const onboard = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.POST("/admin/v1/payments/stripe/onboarding", { params: { header: tenantHeader() } }),
      ),
    onSuccess: (link) => {
      // Stripe-hosted onboarding (or, in simulator mode, this page again).
      if (new URL(link.url, location.href).origin === location.origin) {
        void qc.invalidateQueries({ queryKey: key() });
        showToast({ title: t("pay.simulated"), closeLabel: t("common.close") });
      } else location.assign(link.url);
    },
  }));
  const refresh = createMutation(() => ({
    mutationFn: () =>
      unwrap(api.POST("/admin/v1/payments/stripe/refresh", { params: { header: tenantHeader() } })),
    onSuccess: (data) => qc.setQueryData(key(), data),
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
      setTimeout(() => void qc.invalidateQueries({ queryKey: key() }), 3000);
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
    return a.ready
      ? { tone: "success", label: t("pay.stripeReady") }
      : { tone: "warning", label: t("pay.stripeNotReady") };
  };
  const explanation = () => {
    if (!status.data?.mode) return t("pay.stripeNotConfigured");
    if (!account()) return t("pay.stripeNoAccount");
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
        <Show when={status.data?.mode === "simulator"}>
          <p class="text-sm text-warning-700">{t("pay.stripeSimulator")}</p>
        </Show>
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
