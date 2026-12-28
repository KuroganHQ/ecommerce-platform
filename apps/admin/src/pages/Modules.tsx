import {
  Alert,
  Badge,
  Button,
  Card,
  ConfirmDialog,
  type IconName,
  linkClass,
  SelectField,
  TextField,
} from "@platform/ui";
import { A, useLocation } from "@solidjs/router";
import { createMutation, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, type JSX, Match, onMount, Show, Switch } from "solid-js";
import { PageHeader, QueryState, showSection } from "../components/Page.tsx";
import { PaymentMethodTicks } from "../components/PaymentMethodTicks.tsx";
import { errorMessage, formatDateTime, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, tenantId, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import {
  type Action,
  aboutOf,
  badges,
  changedValues,
  type Field,
  fieldGroups,
  fieldProblem,
  hasAccount,
  helpOf,
  keepsStored,
  labelOf,
  type Module,
  nameOf,
  nextStep,
  otherSteps,
  refusedPart,
  say,
  useModules,
  useStripe,
} from "../lib/modules.ts";
import { PARCEL_SIZES } from "../lib/orders.ts";
import { nothingKnown, stripeOffers } from "../lib/stripe-offers.ts";
import { countryName, EU_COUNTRIES } from "./TaxProfile.tsx";

const coverage = (m: Module) =>
  t("modules.coverage", {
    countries: EU_COUNTRIES.every((c) => m.countries.includes(c))
      ? t("modules.wholeEu")
      : m.countries.map(countryName).join(", "),
    currencies: m.currencies.join(", "),
  });

export default function Modules() {
  const { can } = useMembership();
  return (
    <div class="max-w-4xl">
      <PageHeader title={t("modules.title")} description={t("modules.description")} />
      <Show when={!can("admin")}>
        <Alert tone="info" class="mb-4">
          {t("modules.adminOnly")}
        </Alert>
      </Show>
      <Show when={tenantId()} keyed>
        {(_shop) => <Groups editable={can("admin")} />}
      </Show>
    </div>
  );
}

function Groups(props: { editable: boolean }) {
  const query = useModules();
  const of = (group: Module["group"]) => query.data?.items.filter((m) => m.group === group) ?? [];
  const Rows = (rows: { group: Module["group"]; children: (m: () => Module) => JSX.Element }) => (
    <ul class="divide-y divide-border">
      <For each={of(rows.group).map((m) => m.key)}>
        {(key) => (
          <Show when={of(rows.group).find((m) => m.key === key)}>{(m) => rows.children(m)}</Show>
        )}
      </For>
    </ul>
  );
  return (
    <Show when={query.data} fallback={<QueryState query={query}>{() => null}</QueryState>}>
      <div class="grid gap-4">
        <Card
          labelledBy="module-carriers"
          padding="none"
          title={t("modules.carriers")}
          description={t("modules.carriersDesc")}
        >
          <Rows group="delivery">
            {(m) => <AccountRow module={m()} editable={props.editable} />}
          </Rows>
        </Card>
        <Card
          labelledBy="module-payments"
          padding="none"
          title={t("modules.payments")}
          description={t("modules.paymentsDesc")}
        >
          <Rows group="payment">
            {(m) => (
              <Show
                when={hasAccount(m())}
                fallback={
                  <Row module={m()}>
                    <Show when={m().key === "stripe"}>
                      <StripeOffers connected={m().set_up} />
                    </Show>
                    <A class={`w-fit text-sm ${linkClass}`} href="/settings/payments">
                      {t("modules.paymentSettings")}
                      <span class="sr-only">: {nameOf(m())}</span>
                    </A>
                  </Row>
                }
              >
                <AccountRow module={m()} editable={props.editable} />
              </Show>
            )}
          </Rows>
        </Card>
      </div>
    </Show>
  );
}

function Row(props: {
  module: Module;
  ref?: (el: HTMLLIElement) => void;
  action?: JSX.Element;
  children?: JSX.Element;
}) {
  return (
    <li ref={props.ref} class="flex flex-col gap-1 px-4 sm:px-5 py-3">
      <div class="flex min-h-control flex-wrap items-center justify-between gap-x-3 gap-y-2">
        <div class="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
          <h3 id={`module-${props.module.key}`} class="text-sm font-semibold text-heading">
            {nameOf(props.module)}
          </h3>
          <For each={badges(props.module)}>
            {(badge) => <Badge tone={badge.tone}>{badge.label}</Badge>}
          </For>
        </div>
        {props.action}
      </div>
      <p class="text-sm">{aboutOf(props.module)}</p>
      <p class="text-sm text-muted-foreground">{coverage(props.module)}</p>
      <Show when={props.module.key === "besteron" && props.module.open_to_customers}>
        <p class="text-sm">{t("modules.besteron_open_notes")}</p>
      </Show>
      <Show when={props.module.key === "gopay" && props.module.open_to_customers}>
        <p class="text-sm">{t("modules.gopay_open_notes")}</p>
      </Show>
      <Show when={props.module.return_url}>
        {(address) => (
          <>
            <p class="text-sm">{t("modules.tatrapay_open_notes")}</p>
            <p class="text-sm">
              {t("modules.tatrapay_return_url")}{" "}
              <code class="select-all break-all">{address()}</code>
            </p>
          </>
        )}
      </Show>
      {props.children}
    </li>
  );
}

const offerTones = {
  offered: "success",
  waiting: "warning",
  off: "neutral",
  unfinished: "turn",
  unknown: "neutral",
} as const;

function StripeOffers(props: { connected: boolean }) {
  const stripe = useStripe();
  const offers = () => {
    const account = stripe.data?.account;
    if (account) return stripeOffers(account);
    return props.connected && stripe.isError ? nothingKnown : [];
  };
  return (
    <Show when={offers().length}>
      <h4 class="mt-1 text-sm font-semibold">{t("modules.stripeOffers")}</h4>
      <ul class="grid gap-2 text-sm">
        <For each={offers()}>
          {([offer, ways]) => (
            <li class="flex flex-wrap items-center gap-x-2 gap-y-1">
              <Badge tone={offerTones[offer]}>{t(`modules.offer_${offer}`)}</Badge>
              <span>{ways.map((way) => t(`paymentWays.${way}`)).join(", ")}</span>
              <p class="basis-full text-muted-foreground">
                <Show when={offer === "offered"}>
                  {ways.includes("apple_pay") && `${t("modules.offerWallets")} `}
                  {(ways.includes("blik") || ways.includes("p24")) && `${t("modules.offerZloty")} `}
                </Show>
                {t(`modules.offerAdvice_${offer}`)}
              </p>
            </li>
          )}
        </For>
      </ul>
      <a
        href="https://dashboard.stripe.com/settings/payment_methods"
        class={`w-fit text-sm ${linkClass}`}
        target="_blank"
        rel="noreferrer"
      >
        {t("modules.stripeSettings")}
      </a>
    </Show>
  );
}

function AccountRow(props: { module: Module; editable: boolean }) {
  const qc = useQueryClient();
  const queryKey = tenantKey("modules");
  const params = {
    header: tenantHeader(),
    path: { key: props.module.key },
  };
  const location = useLocation();
  const [open, setOpen] = createSignal(false);
  const [asking, setAsking] = createSignal<"switchOff" | "disconnect">();
  const [addressLeft, setAddressLeft] = createSignal(false);
  let row: HTMLLIElement | undefined;
  let nextButton: HTMLButtonElement | undefined;
  const name = () => nameOf(props.module);
  onMount(() => {
    if (location.hash === `#module-${props.module.key}`) showSection(`module-${props.module.key}`);
  });

  const show = async (changed: Module) => {
    await qc.cancelQueries({ queryKey });
    qc.setQueryData<Schemas["ModuleList"]>(
      queryKey,
      (list) => list && { items: list.items.map((m) => (m.key === changed.key ? changed : m)) },
    );
    void qc.invalidateQueries({ queryKey });
  };
  const check = async () =>
    show(await unwrap(api.POST("/admin/v1/modules/{key}/check", { params })));
  const turn = async (enabled: boolean) =>
    show(await unwrap(api.PUT("/admin/v1/modules/{key}/enabled", { params, body: { enabled } })));
  const save = async (body: Schemas["ModuleAccountInput"]) => {
    setAddressLeft(false);
    await show(await unwrap(api.PUT("/admin/v1/modules/{key}/account", { params, body })));
    setOpen(false);
    await check();
  };
  const disconnect = async () => {
    const left = await unwrap(api.DELETE("/admin/v1/modules/{key}/account", { params }));
    setAddressLeft(left?.address_left ?? false);
    setOpen(false);
    const none = { set_up: false, account_version: null, check: null, settings: {} };
    await show({ ...props.module, ...none, enabled: false });
  };
  const work = createMutation(() => ({
    mutationFn: async (step: { run: () => Promise<unknown>; action: Action }) => step.run(),
    onError: () => qc.invalidateQueries({ queryKey }),
    onSettled: () =>
      setTimeout(() => {
        const focus = document.activeElement;
        if (focus !== document.body && !row?.contains(focus)) return;
        const refused = row?.querySelector<HTMLElement>("[aria-invalid=true]");
        if (!open()) nextButton?.focus();
        else if (refused) refused.focus();
        else if (focus?.tagName !== "INPUT") row?.querySelector<HTMLElement>("form input")?.focus();
      }),
  }));
  const busy = (action: Action) => work.isPending && work.variables.action === action;

  const start = (action: Action) => {
    if (action === "change") setOpen(!open());
    else if (action === "check") work.mutate({ action, run: check });
    else if (action === "switchOn") work.mutate({ action, run: () => turn(true) });
    else {
      work.reset();
      setAsking(action);
    }
  };
  const stepLabel = (action: Action) =>
    t(action === "change" && !props.module.set_up ? "modules.setUp" : `modules.${action}`);
  const Step = (step: { action: Action; next?: boolean }) => (
    <Button
      ref={(el: HTMLButtonElement) => {
        if (step.next) nextButton = el;
      }}
      size={step.next ? "medium" : "small"}
      category={step.next ? "primary" : "tertiary"}
      variant={step.next && step.action !== "switchOff" && !open() ? "confirm" : "default"}
      icon={step.next ? undefined : stepIcons[step.action]}
      loading={busy(step.action)}
      disabled={work.isPending}
      aria-label={`${stepLabel(step.action)}: ${name()}`}
      aria-expanded={step.action === "change" ? open() : undefined}
      onClick={() => start(step.action)}
    >
      {stepLabel(step.action)}
    </Button>
  );
  return (
    <Row
      ref={(el) => {
        row = el;
      }}
      module={props.module}
      action={
        <Show when={props.editable}>
          <Step action={nextStep(props.module)} next />
        </Show>
      }
    >
      <State module={props.module} checking={busy("change") || busy("check")} />
      <Show when={props.module.enabled && props.module.group === "delivery"}>
        <A class={`w-fit text-sm ${linkClass}`} href="/settings/shipping">
          {t("modules.toMethods")}
        </A>
      </Show>
      <Show when={addressLeft()}>
        <Alert tone="warning">{t("modules.paypal_address_left")}</Alert>
      </Show>
      <Show when={work.error && !refusedField(work.error)}>
        <Alert tone="error">{errorMessage(work.error)}</Alert>
      </Show>
      <Show when={props.editable && otherSteps(props.module).length}>
        <div class="-ml-3 flex flex-wrap gap-1">
          <For each={otherSteps(props.module)}>{(action) => <Step action={action} />}</For>
        </div>
      </Show>
      <Show when={props.editable && open()}>
        <AccountForm
          module={props.module}
          pending={work.isPending}
          refused={refusedField(work.error)}
          onSave={(account) => work.mutate({ action: "change", run: () => save(account) })}
          onCancel={() => {
            setOpen(false);
            work.reset();
            row?.querySelector<HTMLElement>("[aria-expanded]")?.focus();
          }}
        />
      </Show>
      <ConfirmDialog
        open={asking() !== undefined}
        onOpenChange={(on) => !on && setAsking(undefined)}
        title={say(props.module, asking() === "disconnect" ? "disconnectTitle" : "offTitle", {
          carrier: name(),
        })}
        description={say(props.module, asking() === "disconnect" ? "disconnectDesc" : "offDesc", {
          carrier: name(),
        })}
        confirmLabel={t(asking() === "disconnect" ? "modules.disconnect" : "modules.switchOff")}
        cancelLabel={t("common.cancel")}
        danger
        onConfirm={() => {
          const action = asking() ?? "switchOff";
          setAsking(undefined);
          work.mutate({
            action,
            run: action === "disconnect" ? disconnect : () => turn(false),
          });
        }}
      />
    </Row>
  );
}

const refusedField = (error: unknown) =>
  error instanceof ApiError && error.code === "invalid_carrier_account" ? error.field : undefined;

const stepIcons: Record<Action, IconName> = {
  change: "pencil",
  check: "retry",
  switchOn: "power",
  switchOff: "power",
  disconnect: "disconnect",
};

function State(props: { module: Module; checking: boolean }) {
  const on = () => props.module.enabled;
  const result = (): Schemas["CheckResult"] | "none" | "missing" | undefined => {
    if (!props.module.set_up) return on() ? "missing" : undefined;
    return props.module.check?.result ?? "none";
  };
  const params = () => ({
    carrier: nameOf(props.module),
    date: props.module.check ? formatDateTime(props.module.check.at) : "",
    part: refusedPart(props.module),
    banks: (props.module.check?.banks ?? []).join(", "),
  });
  const tell = (key: string) => say(props.module, key, params());
  const then = (problem: string) => {
    if (!on()) return tell("then_blocked");
    if (problem === "refused") return tell("then_failing");
    return problem === "missing" ? "" : tell("then_still");
  };
  const problem = () => {
    const r = result();
    return r === "passed" || props.checking ? undefined : r;
  };
  return (
    <>
      <p role="status" class="text-sm empty:hidden">
        <Switch>
          <Match when={props.checking}>{t("modules.checking", params())}</Match>
          <Match when={result() === "passed"}>
            {tell("result_passed")} {tell(on() ? "then_on" : "then_ready")}
          </Match>
        </Switch>
      </p>
      <Show when={problem()} keyed>
        {(r) => (
          <Alert
            class="my-1"
            tone={r === "refused" || r === "missing" ? "error" : "warning"}
            live={r === "unreachable"}
            title={tell(`result_${r}`)}
          >
            {tell(`advice_${r}`)} {then(r)}
          </Alert>
        )}
      </Show>
    </>
  );
}

function choicesOf(module: Module, f: Field) {
  if (f.kind === "country")
    return [
      { value: "", label: t("modules.chooseCountry") },
      ...module.countries.map((c) => ({ value: c, label: countryName(c) })),
    ];
  if (f.kind === "cod_service")
    return [
      { value: "", label: t("modules.chooseCodService") },
      ...(["41", "DU", "none"] as const).map((s) => ({
        value: s,
        label: t(`modules.codServices.${s}`),
      })),
    ];
  return [
    { value: "", label: t("modules.chooseParcelSize") },
    ...PARCEL_SIZES.map((s) => ({ value: s, label: t(`modules.parcelSizes.${s}`) })),
  ];
}

function AccountForm(props: {
  module: Module;
  pending: boolean;
  refused: string | undefined;
  onSave: (account: Schemas["ModuleAccountInput"]) => void;
  onCancel: () => void;
}) {
  const module = { ...props.module, settings: { ...props.module.settings } };
  const { fields, settings } = module;
  const groups = fieldGroups(module);
  const inputs: Record<string, HTMLInputElement | HTMLSelectElement> = {};
  const [typed, setTyped] = createSignal<Record<string, string>>({ ...settings });
  const [sent, setSent] = createSignal<Record<string, string>>();
  const value = (f: Field) => typed()[f.key] ?? "";
  const problem = (f: Field) => {
    const before = sent();
    if (!before) return undefined;
    if (props.refused === f.key && before[f.key] === value(f))
      return t(f.key === "cod_account" ? "modules.refusedAccount" : "modules.refusedValue");
    return fieldProblem(module, f, typed());
  };
  const help = (f: Field) =>
    keepsStored(module, f, typed())
      ? `${helpOf(module, f)} ${t("modules.kept")}`
      : helpOf(module, f);
  const Input = (input: { field: Field }) => {
    const f = input.field;
    const ref = (el: HTMLInputElement | HTMLSelectElement) => {
      inputs[f.key] = el;
    };
    const set = (v: string) => setTyped({ ...typed(), [f.key]: v });
    if (f.kind === "payment_methods")
      return (
        <PaymentMethodTicks
          ref={ref}
          label={labelOf(module, f)}
          description={help(f)}
          disabled={props.pending}
          value={value(f)}
          onChange={set}
          error={problem(f)}
        />
      );
    return (
      <Show
        when={(f.kind === "text" || f.kind === "password") && f.kind}
        fallback={
          <SelectField
            ref={ref}
            label={labelOf(module, f)}
            description={help(f)}
            required={f.required}
            disabled={props.pending}
            value={value(f)}
            options={choicesOf(module, f)}
            onChange={set}
            error={problem(f)}
          />
        }
      >
        {(type) => (
          <TextField
            ref={ref}
            label={labelOf(module, f)}
            description={help(f)}
            type={type()}
            autocomplete={type() === "password" ? "new-password" : "off"}
            required={f.required && !keepsStored(module, f, typed())}
            readOnly={props.pending}
            value={value(f)}
            onChange={set}
            error={problem(f)}
          />
        )}
      </Show>
    );
  };
  onMount(() => inputs[fields[0]?.key ?? ""]?.focus());
  return (
    <form
      noValidate
      class="flex max-w-xl flex-col gap-4 pt-2 pb-1"
      onSubmit={(event) => {
        event.preventDefault();
        if (props.pending) return;
        const now = Object.fromEntries(fields.map((f) => [f.key, value(f)]));
        setSent(now);
        const wrong = fields.find((f) => fieldProblem(module, f, now));
        if (wrong) inputs[wrong.key]?.focus();
        else {
          const { account_version } = module;
          props.onSave({ account_version, settings: changedValues(module, now) });
        }
      }}
    >
      <For each={groups}>
        {(group) => (
          <Show
            when={group.name}
            fallback={<For each={group.fields}>{(f) => <Input field={f} />}</For>}
          >
            <fieldset class="flex min-w-0 flex-col gap-4 rounded-md border border-border px-4 pt-2 pb-4">
              <legend class="px-1 text-base font-semibold text-heading">{group.name}</legend>
              <For each={group.fields}>{(f) => <Input field={f} />}</For>
            </fieldset>
          </Show>
        )}
      </For>
      <div class="flex flex-wrap gap-2">
        <Button type="submit" variant="confirm" loading={props.pending}>
          {t("modules.saveAndCheck")}
        </Button>
        <Button disabled={props.pending} onClick={() => props.onCancel()}>
          {t("common.cancel")}
        </Button>
      </div>
    </form>
  );
}
