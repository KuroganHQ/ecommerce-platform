import {
  Alert,
  Badge,
  Button,
  Card,
  Checkbox,
  Collapse,
  Dialog,
  EmptyState,
  SelectField,
  showToast,
  TextField,
  Toggle,
  type Tone,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, createUniqueId, For, Index, type JSX, Show } from "solid-js";
import {
  PageHeader,
  QueryState,
  showSection,
  Th,
  tableClass,
  tdClass,
} from "../components/Page.tsx";
import { rowTitleClass } from "../components/Row.tsx";
import { errorMessage, formatDateTime, locale, plural, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, tenantId, unwrap } from "../lib/api.ts";
import { type Delay, flowConfig, fromHours, stepCount, toHours } from "../lib/flows.ts";
import { tenantKey, useMembership } from "../lib/me.ts";

type Definition = Schemas["FlowDefinition"];
type Run = Schemas["FlowRun"];
type Kind = "abandoned_cart" | "watchdog" | "review_invite";
const KINDS: Kind[] = ["abandoned_cart", "review_invite", "watchdog"];
const kindOf = (k: string): Kind | undefined => KINDS.find((x) => x === k);

type RunStatus = "active" | "completed" | "cancelled" | "failed";
const RUN_STATUSES: RunStatus[] = ["active", "completed", "cancelled", "failed"];
const runTone: Record<RunStatus, Tone> = {
  active: "info",
  completed: "success",
  cancelled: "neutral",
  failed: "error",
};

export function kindLabel(kind: string): string {
  const known = kindOf(kind);
  return known ? t(`flows.kind_${known}`) : kind;
}
export function RunState(props: { status: string }) {
  const known = () => RUN_STATUSES.find((s) => s === props.status);
  return (
    <Show when={known()} fallback={<Badge>{props.status}</Badge>}>
      {(status) => <Badge tone={runTone[status()]}>{t(`flows.status_${status()}`)}</Badge>}
    </Show>
  );
}

const REASONS = [
  "manual",
  "all_steps",
  "order_placed",
  "unsubscribed",
  "consent_withdrawn",
  "cart_closed",
  "cart_missing",
  "disabled",
  "flow_disabled",
  "flow_cancelled",
  "schedule_exhausted",
  "shop_closed",
  "order_missing",
  "order_not_delivered",
  "order_closed",
  "retry_exhausted",
  "fired",
  "watch_unsubscribed",
  "source_missing",
  "review_invites",
  "heureka_asks",
] as const;
type Reason = (typeof REASONS)[number];
export function reasonLabel(reason: string | null | undefined): string {
  if (!reason) return "";
  const known = REASONS.find((r): r is Reason => r === reason);
  return known ? t(`flows.reason_${known}`) : reason;
}

const toastError = (err: unknown) =>
  showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });

function schedule(kind: Kind, hours: readonly number[]): string {
  if (kind === "watchdog") return t("flows.when_watchdog");
  if (kind === "review_invite" && hours[0] === 0) return t("flows.whenDelivered");
  const times = hours.map(fromHours).map(({ count, unit }) => {
    const n = Number(count);
    return unit === "days" ? plural("flows.afterDays", n) : plural("flows.afterHours", n);
  });
  const list = new Intl.ListFormat(locale(), { type: "conjunction" }).format(times);
  return t(`flows.when_${kind}`, { times: list });
}

const SHOWN_RUNS = 10;

interface Editing {
  kind: Kind;
  definition: Definition;
}

interface FlowChange {
  shop: string | null;
  change: Schemas["FlowDefinitionChange"];
}

function useFlowChange(
  kind: () => Kind,
  onSaved: (change: Schemas["FlowDefinitionChange"]) => void,
) {
  const qc = useQueryClient();
  return createMutation(() => ({
    mutationFn: async ({ shop, change }: FlowChange) =>
      shop === tenantId()
        ? unwrap(
            api.PUT("/admin/v1/flows/{kind}", {
              params: { header: tenantHeader(), path: { kind: kind() } },
              body: change,
            }),
          )
        : undefined,
    scope: { id: `flow-${kind()}` },
    onSuccess: (_, { shop, change }) => {
      if (shop === tenantId()) onSaved(change);
    },
    onSettled: () => qc.invalidateQueries({ queryKey: tenantKey("flows") }),
    onError: toastError,
  }));
}

const done = (title: string) => showToast({ title, closeLabel: t("common.close") });

export default function Flows() {
  const { can } = useMembership();
  const [all, setAll] = createSignal(false);
  const [editing, setEditing] = createSignal<Editing>();
  const flows = createQuery(() => ({
    queryKey: tenantKey("flows"),
    queryFn: () => unwrap(api.GET("/admin/v1/flows", { params: { header: tenantHeader() } })),
  }));
  const runs = createQuery(() => ({
    queryKey: tenantKey("flow-runs"),
    queryFn: () => unwrap(api.GET("/admin/v1/flows/runs", { params: { header: tenantHeader() } })),
  }));
  const definition = (kind: Kind) => flows.data?.items.find((d) => d.kind === kind);

  return (
    <>
      <PageHeader
        title={t("flows.title")}
        description={t("flows.description")}
        actions={
          <Button class="@2xl:hidden" onClick={() => showSection("flow-runs")}>
            {t("flows.runsTitle")}
          </Button>
        }
      />
      <Show
        when={!flows.isError && flows.data}
        fallback={<QueryState query={flows}>{() => null}</QueryState>}
      >
        <Show when={!can("admin")}>
          <Alert tone="info" class="mb-4">
            {t("flows.readOnly")}
          </Alert>
        </Show>
        <div class="grid gap-4 @2xl:grid-cols-2 @5xl:grid-cols-3">
          <For each={KINDS}>
            {(kind) => (
              <Show when={definition(kind)}>
                {(d) => (
                  <FlowCard
                    kind={kind}
                    definition={d()}
                    editable={can("admin")}
                    onEdit={() => setEditing({ kind, definition: d() })}
                  />
                )}
              </Show>
            )}
          </For>
        </div>
      </Show>

      <Card
        labelledBy="flow-runs"
        class="mt-4"
        padding="none"
        title={t("flows.runsTitle")}
        footer={
          !all() && (runs.data?.items.length ?? 0) > SHOWN_RUNS ? (
            <Button onClick={() => setAll(true)}>{t("flows.showAll")}</Button>
          ) : undefined
        }
      >
        <QueryState query={runs}>
          {(data) => (
            <Show
              when={data.items.length > 0}
              fallback={
                <EmptyState
                  icon="mail"
                  title={t("flows.emptyRuns")}
                  description={t("flows.emptyRunsDesc")}
                />
              }
            >
              <table class={tableClass}>
                <thead>
                  <tr>
                    <Th>{t("flows.who")}</Th>
                    <Th class="hidden @2xl:table-cell">{t("flows.whatNow")}</Th>
                  </tr>
                </thead>
                <tbody>
                  <For each={all() ? data.items : data.items.slice(0, SHOWN_RUNS)}>
                    {(r) => <RunRow run={r} />}
                  </For>
                </tbody>
              </table>
            </Show>
          )}
        </QueryState>
      </Card>

      <Show when={editing()}>
        {(e) => (
          <FlowDialog
            kind={e().kind}
            definition={e().definition}
            onClose={() => setEditing(undefined)}
          />
        )}
      </Show>

      <Show when={flows.data?.test_clock_now}>
        {(now) => <TestClock now={now()} editable={can("admin")} />}
      </Show>
    </>
  );
}

export const recipient = (r: Run) =>
  r.customer_name ?? r.email ?? (r.customer_id ? t("flows.customer") : t("flows.visitor"));

const runNews = (r: Run) =>
  r.status === "active"
    ? t("flows.nextOn", { date: formatDateTime(r.due_at) })
    : reasonLabel(r.exit_reason);

function RunRow(props: { run: Run }) {
  const news = () => (
    <span class="flex flex-wrap items-center gap-x-2 gap-y-1">
      <RunState status={props.run.status} />
      <span class="text-muted-foreground">{runNews(props.run)}</span>
    </span>
  );
  return (
    <tr class="relative hover:bg-subtle">
      <td class={tdClass}>
        <A href={`/marketing/flows/runs/${props.run.id}`} class={rowTitleClass}>
          {recipient(props.run)}
        </A>
        <p class="wrap-anywhere text-xs text-muted-foreground">
          {[kindLabel(props.run.kind), props.run.customer_name && props.run.email]
            .filter(Boolean)
            .join(" · ")}
        </p>
        <div class="mt-1 @2xl:hidden">{news()}</div>
      </td>
      <td class={`${tdClass} hidden @2xl:table-cell`}>{news()}</td>
    </tr>
  );
}

function FlowCard(props: Editing & { editable: boolean; onEdit: () => void }) {
  const save = useFlowChange(
    () => props.kind,
    (change) =>
      done(
        t(change.enabled ? "flows.switchedOn" : "flows.switchedOff", {
          flow: kindLabel(props.kind),
        }),
      ),
  );
  const enabled = () =>
    (save.isPending ? save.variables?.change.enabled : undefined) ?? props.definition.enabled;
  const percent = () => props.definition.config.coupon_percent;

  return (
    <Card
      labelledBy={`flow-${props.kind}`}
      title={kindLabel(props.kind)}
      actions={
        <>
          <Badge tone={enabled() ? "success" : "neutral"}>
            {enabled() ? t("flows.enabled") : t("flows.disabled")}
          </Badge>
          <Toggle
            hideLabel
            label={kindLabel(props.kind)}
            checked={enabled()}
            disabled={!props.editable}
            onChange={(on) => save.mutate({ shop: tenantId(), change: { enabled: on } })}
          />
        </>
      }
    >
      <div class="flex h-full flex-col gap-4 text-sm">
        <p class="text-muted-foreground">{t(`flows.desc_${props.kind}`)}</p>
        <dl class="grid gap-3 [&_dt]:text-muted-foreground">
          <div>
            <dt>{t("flows.when")}</dt>
            <dd class="font-semibold text-heading">
              {schedule(props.kind, props.definition.config.delays_hours)}
            </dd>
          </div>
          <Show when={props.kind === "abandoned_cart"}>
            <div>
              <dt>{t("flows.discount")}</dt>
              <dd class="font-semibold text-heading">
                {percent() == null
                  ? t("flows.noDiscount")
                  : t("flows.discountText", { percent: String(percent()) })}
              </dd>
            </div>
          </Show>
          <div>
            <dt>{t("flows.sentLately")}</dt>
            <dd class="figures font-semibold text-heading">{props.definition.sent_30_days}</dd>
          </div>
        </dl>
        <Show when={props.editable && props.kind !== "watchdog"}>
          <div class="mt-auto">
            <Button disabled={save.isPending} onClick={() => props.onEdit()}>
              {t("flows.change")}
              <span class="sr-only">: {kindLabel(props.kind)}</span>
            </Button>
          </div>
        </Show>
      </div>
    </Card>
  );
}

const STEP_LABELS = ["flows.firstAfter", "flows.secondAfter", "flows.thirdAfter"] as const;

function FlowDialog(props: Editing & { onClose: () => void }) {
  const { kind, definition } = props;
  const save = useFlowChange(
    () => kind,
    () => {
      props.onClose();
      done(t("flows.saved", { flow: kindLabel(kind) }));
    },
  );
  const formId = createUniqueId();
  const cart = kind === "abandoned_cart";
  const [delays, setDelays] = createSignal<Delay[]>(
    Array.from({ length: stepCount(kind) }, (_, i) => {
      const hours = definition.config.delays_hours[i];
      return hours === undefined ? { count: "", unit: "days" } : fromHours(hours);
    }),
  );
  const [couponOn, setCouponOn] = createSignal(definition.config.coupon_percent != null);
  const [coupon, setCoupon] = createSignal(String(definition.config.coupon_percent ?? 10));
  const [error, setError] = createSignal<"flows.errDelays" | "flows.errCoupon">();
  const set = (i: number, patch: Partial<Delay>) =>
    setDelays(delays().map((d, j) => (i === j ? { ...d, ...patch } : d)));
  const stepLabel = (i: number) =>
    t(cart ? (STEP_LABELS[i] ?? "flows.thirdAfter") : "flows.reviewAfter");
  const submit = (e: SubmitEvent) => {
    e.preventDefault();
    const config = flowConfig(kind, delays().map(toHours), cart && couponOn() ? coupon() : null);
    if (typeof config === "string") setError(config);
    else {
      setError(undefined);
      save.mutate({ shop: tenantId(), change: { config } });
    }
  };
  return (
    <Dialog
      open
      size="sm"
      onOpenChange={(open) => !open && props.onClose()}
      title={kindLabel(kind)}
      description={cart ? t("flows.fewerHint") : undefined}
      footer={
        <>
          <Button onClick={() => props.onClose()}>{t("common.cancel")}</Button>
          <Button type="submit" form={formId} variant="confirm" loading={save.isPending}>
            {t("common.save")}
          </Button>
        </>
      }
    >
      <form id={formId} class="grid gap-4" noValidate onSubmit={submit}>
        <Index each={delays()}>
          {(delay, i) => (
            <div class="flex items-end gap-2">
              <TextField
                class="flex-1"
                label={stepLabel(i)}
                value={delay().count}
                onChange={(count) => set(i, { count })}
                inputMode="numeric"
                inputClass="figures"
                maxLength={4}
              />
              <SelectField
                class="w-28"
                hideLabel
                label={`${stepLabel(i)}: ${t("flows.unit")}`}
                value={delay().unit}
                options={[
                  { value: "hours", label: t("flows.unit_hours") },
                  { value: "days", label: t("flows.unit_days") },
                ]}
                onChange={(unit) => set(i, { unit: unit === "hours" ? "hours" : "days" })}
              />
            </div>
          )}
        </Index>
        <Show when={error() === "flows.errDelays"}>
          <Alert tone="error">{t("flows.errDelays")}</Alert>
        </Show>
        <Show when={cart}>
          <Checkbox label={t("flows.coupon")} checked={couponOn()} onChange={setCouponOn} />
          <Show when={couponOn()}>
            <TextField
              label={t("flows.couponPercent")}
              description={t("flows.couponHint")}
              value={coupon()}
              onChange={setCoupon}
              inputMode="numeric"
              maxLength={2}
              error={error() === "flows.errCoupon" && t("flows.errCoupon")}
            />
          </Show>
        </Show>
      </form>
    </Dialog>
  );
}

function TestClock(props: { now: string; editable: boolean }): JSX.Element {
  const qc = useQueryClient();
  const [hours, setHours] = createSignal("1");
  const [invalid, setInvalid] = createSignal(false);
  const advance = createMutation(() => ({
    mutationFn: (h: number) =>
      unwrap(
        api.POST("/admin/v1/flows/test-clock/advance", {
          params: { header: tenantHeader() },
          body: { hours: h },
        }),
      ),
    onSuccess: async (r) => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: tenantKey("flows") }),
        qc.invalidateQueries({ queryKey: tenantKey("flow-runs") }),
      ]);
      showToast({
        title: t("flows.clockAdvanced", { time: formatDateTime(r.now) }),
        closeLabel: t("common.close"),
      });
    },
    onError: toastError,
  }));
  return (
    <section aria-labelledby="flow-clock" class="mt-4">
      <Collapse summary={<span id="flow-clock">{t("flows.clockTitle")}</span>}>
        <div class="grid gap-3">
          <p class="max-w-3xl text-sm text-muted-foreground">{t("flows.clockDesc")}</p>
          <p class="figures text-sm font-semibold text-heading" data-testid="flow-clock-now">
            {t("flows.clockNow", { time: formatDateTime(props.now) })}
          </p>
          <Show when={props.editable}>
            <form
              class="flex flex-wrap items-end gap-2"
              noValidate
              onSubmit={(e) => {
                e.preventDefault();
                const h = hours().trim();
                const ok = /^\d{1,4}$/.test(h) && Number(h) >= 1 && Number(h) <= 2160;
                setInvalid(!ok);
                if (ok) advance.mutate(Number(h));
              }}
            >
              <TextField
                label={t("flows.clockHours")}
                value={hours()}
                onChange={setHours}
                inputMode="numeric"
                maxLength={4}
                class="w-40"
                error={invalid() ? t("flows.errHours") : undefined}
              />
              <Button type="submit" loading={advance.isPending}>
                {t("flows.clockAdvance")}
              </Button>
            </form>
          </Show>
        </div>
      </Collapse>
    </section>
  );
}
