import {
  Badge,
  Button,
  Card,
  ConfirmDialog,
  Dialog,
  linkClass,
  showToast,
  type Tone,
} from "@platform/ui";
import { A, useParams } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, type JSX, Show } from "solid-js";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { errorMessage, formatDateTime, plural, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { mailProblem } from "../lib/emails.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { MessageDetail } from "./Emails.tsx";
import { kindLabel, RunState, reasonLabel, recipient } from "./Flows.tsx";

const stepTone: Record<string, Tone> = {
  sent: "success",
  skipped: "neutral",
  failed: "error",
  waiting: "info",
  uncertain: "warning",
};
const STEP_STATES = ["sent", "skipped", "failed", "waiting"] as const;
const stepLabel = (state: string) => {
  if (state === "uncertain") return t("emails.status_uncertain");
  const known = STEP_STATES.find((s) => s === state);
  return known ? t(`flows.stepStatus_${known}`) : state;
};

export default function FlowRun() {
  const params = useParams();
  const qc = useQueryClient();
  const { can } = useMembership();
  const [confirming, setConfirming] = createSignal(false);
  const run = createQuery(() => ({
    queryKey: tenantKey("flow-runs", params.id),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/flows/runs/{id}", {
          params: { header: tenantHeader(), path: { id: params.id ?? "" } },
        }),
      ),
  }));
  const cancel = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.POST("/admin/v1/flows/runs/{id}/cancel", {
          params: { header: tenantHeader(), path: { id: params.id ?? "" } },
        }),
      ),
    onSuccess: async (detail) => {
      qc.setQueryData(tenantKey("flow-runs", params.id), detail);
      await qc.invalidateQueries({ queryKey: tenantKey("flow-runs") });
      setConfirming(false);
      showToast({ title: t("flows.cancelled"), closeLabel: t("common.close") });
    },
    onError: (err) =>
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") }),
  }));

  return (
    <>
      <PageHeader
        title={run.data ? recipient(run.data.run) : t("flows.title")}
        description={
          <Show when={run.data?.run}>
            {(r) => (
              <span class="flex flex-wrap items-center gap-x-3 gap-y-1">
                <RunState status={r().status} />
                <span>{kindLabel(r().kind)}</span>
              </span>
            )}
          </Show>
        }
        back={{ href: "/marketing/flows", label: t("flows.title") }}
        actions={
          <Show when={can("admin") && run.data?.run.status === "active"}>
            <Button variant="danger" category="secondary" onClick={() => setConfirming(true)}>
              {t("flows.cancel")}
            </Button>
          </Show>
        }
      />
      <QueryState query={run}>
        {(data) => (
          <div class="grid items-start gap-4 @4xl:grid-cols-[minmax(0,1fr)_20rem]">
            <Card labelledBy="run-steps" title={t("flows.emails")} padding="none">
              <Emails detail={data} />
            </Card>
            <Card title={t("flows.about")}>
              <dl class="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-2 text-sm [&_dd]:wrap-anywhere [&_dt]:text-muted-foreground">
                <Show when={data.run.customer_name && data.run.email}>
                  {(email) => <Row label={t("marketing.email")}>{email()}</Row>}
                </Show>
                <Row label={t("flows.startedBy")}>
                  <Source run={data.run} />
                </Row>
                <Show when={data.run.source_at}>
                  {(at) => (
                    <Row label={sourceTime(data.run.source_kind)}>{formatDateTime(at())}</Row>
                  )}
                </Show>
                <Show when={data.run.exit_reason}>
                  {(reason) => <Row label={t("flows.result")}>{reasonLabel(reason())}</Row>}
                </Show>
                <Show when={data.run.attempts > 0}>
                  <Row label={t("flows.attempts")}>{String(data.run.attempts)}</Row>
                </Show>
                <Show when={data.run.last_error}>
                  {(error) => (
                    <Row label={t("flows.lastError")}>
                      <span class="text-error-700">{error()}</span>
                    </Row>
                  )}
                </Show>
              </dl>
            </Card>
          </div>
        )}
      </QueryState>
      <ConfirmDialog
        open={confirming()}
        onOpenChange={setConfirming}
        title={t("flows.cancelTitle")}
        description={t("flows.cancelDesc")}
        confirmLabel={t("flows.cancel")}
        cancelLabel={t("common.close")}
        pending={cancel.isPending}
        danger
        onConfirm={() => cancel.mutate()}
      />
    </>
  );
}

const sourceTime = (kind: string) =>
  kind === "cart" || kind === "order" || kind === "watch" ? t(`flows.at_${kind}`) : kind;

function Source(props: { run: Schemas["FlowRun"] }) {
  return (
    <Show
      when={props.run.source_kind === "order"}
      fallback={props.run.source_kind === "cart" ? t("flows.source_cart") : t("flows.source_watch")}
    >
      <A href={`/orders/${props.run.source_id}`} class={linkClass}>
        {t("flows.source_orderOf")}
      </A>
    </Show>
  );
}

type Step = Schemas["FlowStep"];

const stepTitle = (s: Step) =>
  s.subject ??
  (s.reason === "review_invites"
    ? reasonLabel(s.reason)
    : t("flows.step", { n: String(s.step_number + 1) }));

const stepState = (s: Step) => {
  if (s.status !== "sent" || !s.email_status || s.email_status === "accepted") return s.status;
  return s.email_status === "failed" || s.email_status === "uncertain" ? s.email_status : "waiting";
};

const failedTries = (s: Step) =>
  stepState(s) === "waiting" ? (s.email_attempts ?? 0) - (s.email_status === "sending" ? 1 : 0) : 0;

function Emails(props: { detail: Schemas["FlowRunDetail"] }) {
  const { can } = useMembership();
  const [reading, setReading] = createSignal<Step>();
  const email = (title: string, badge: JSX.Element, text: string, more?: JSX.Element) => (
    <li class="flex flex-wrap items-start justify-between gap-x-4 gap-y-1 px-4 sm:px-5 py-3">
      <div class="min-w-0">
        <p class="wrap-anywhere font-semibold text-heading">{title}</p>
        <p class="figures text-muted-foreground">{text}</p>
        {more}
      </div>
      {badge}
    </li>
  );
  const waiting = () => props.detail.run.status === "active";
  return (
    <>
      <Show
        when={props.detail.steps.length > 0 || waiting()}
        fallback={<p class="p-4 text-sm text-muted-foreground">{t("flows.noSteps")}</p>}
      >
        <ul class="divide-y divide-border text-sm">
          <For each={props.detail.steps}>
            {(s) =>
              email(
                stepTitle(s),
                <Badge tone={stepTone[stepState(s)] ?? "neutral"}>{stepLabel(stepState(s))}</Badge>,
                [
                  s.subject && t("flows.step", { n: String(s.step_number + 1) }),
                  s.status !== "sent" && reasonLabel(s.reason),
                  formatDateTime(s.executed_at),
                ]
                  .filter(Boolean)
                  .join(" · "),
                <>
                  <Show when={failedTries(s)}>
                    {(tried) => (
                      <p class="text-muted-foreground">{plural("flows.tried", tried())}</p>
                    )}
                  </Show>
                  <Show when={stepState(s) === "failed" && s.email_error}>
                    {(error) => (
                      <p class="wrap-anywhere text-error-700">
                        {t("flows.whyNotDelivered", { reason: mailProblem(error()) })}
                      </p>
                    )}
                  </Show>
                  <Show when={can("admin") && s.message_id}>
                    <button type="button" class={linkClass} onClick={() => setReading(s)}>
                      {t("flows.openEmail")}
                      <span class="sr-only">: {stepTitle(s)}</span>
                    </button>
                  </Show>
                </>,
              )
            }
          </For>
          <Show when={waiting()}>
            {email(
              t("flows.step", { n: String(props.detail.run.next_step + 1) }),
              <Badge tone="info">{t("flows.stepStatus_waiting")}</Badge>,
              t("flows.goesOut", { date: formatDateTime(props.detail.run.due_at) }),
              <Show when={props.detail.steps.some((s) => stepState(s) === "failed")}>
                <p class="text-muted-foreground">{t("flows.stillGoes")}</p>
              </Show>,
            )}
          </Show>
        </ul>
      </Show>
      <Dialog
        open={reading() !== undefined}
        onOpenChange={(open) => !open && setReading(undefined)}
        title={(() => {
          const step = reading();
          return step ? stepTitle(step) : "";
        })()}
        closeLabel={t("common.close")}
      >
        <Show when={reading()?.message_id}>{(id) => <MessageDetail id={id()} />}</Show>
      </Dialog>
    </>
  );
}

function Row(props: { label: string; children: JSX.Element }) {
  return (
    <>
      <dt>{props.label}</dt>
      <dd>{props.children}</dd>
    </>
  );
}
