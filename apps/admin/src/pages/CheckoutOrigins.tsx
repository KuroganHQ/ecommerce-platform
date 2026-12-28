import {
  Alert,
  Badge,
  Button,
  Card,
  Checkbox,
  Collapse,
  Dialog,
  EmptyState,
  Icon,
  PermissionDenied,
  showToast,
  type Tone,
} from "@platform/ui";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, type JSX, Match, Show, Switch } from "solid-js";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { errorMessage, formatDateTime, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";

type Origin = Schemas["CheckoutOrigin"];
type Mode = Schemas["CheckoutMode"];

type Action = { kind: "history"; origin: Origin } | { kind: "mode"; origin: Origin; to: Mode };

const ATTESTATION_VERSION = 1;

const otherMode = (m: Mode): Mode => (m === "isolated" ? "same_origin" : "isolated");
const shopHost = (o: Origin) => new URL(o.origin).host;
const checkoutAt = (o: Origin, mode: Mode) =>
  mode === "isolated" ? `checkout.${shopHost(o)}` : shopHost(o);

const STEP = {
  done: { icon: "check-circle", color: "text-success-600", label: "checkoutOrigins.done" },
  missing: { icon: "warning", color: "text-warning-600", label: "checkoutOrigins.missing" },
  later: { icon: "information-o", color: "text-info-600", label: "checkoutOrigins.notYet" },
} as const;

function Step(props: { is: keyof typeof STEP; children: JSX.Element }) {
  return (
    <li class="flex items-start gap-2 text-sm">
      <Icon
        name={STEP[props.is].icon}
        label={t(STEP[props.is].label)}
        class={`mt-0.5 ${STEP[props.is].color}`}
      />
      <span class="min-w-0 wrap-anywhere">{props.children}</span>
    </li>
  );
}

export default function CheckoutOrigins() {
  const qc = useQueryClient();
  const { can } = useMembership();
  const [action, setAction] = createSignal<Action | null>(null);
  const [attested, setAttested] = createSignal(false);
  const [error, setError] = createSignal<string>();

  const origins = createQuery(() => ({
    queryKey: tenantKey("checkout-origins"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/checkout-origins", { params: { header: tenantHeader() } })),
    enabled: can("admin"),
  }));

  const open = (a: Action) => {
    setError(undefined);
    setAttested(false);
    setAction(a);
  };
  const close = () => setAction(null);
  const done = async (title: string) => {
    close();
    await qc.invalidateQueries({ queryKey: tenantKey("checkout-origins") });
    showToast({ title, closeLabel: t("common.close") });
  };

  const history = createMutation(() => ({
    mutationFn: (v: { origin: string; attested: boolean }) =>
      unwrap(
        api.POST("/admin/v1/checkout-origins/history", {
          params: { header: tenantHeader() },
          body: {
            origin: v.origin,
            attestation_version: v.attested ? ATTESTATION_VERSION : null,
          },
        }),
      ),
    onSuccess: (o) => done(t("checkoutOrigins.historyRecorded", { host: shopHost(o) })),
    onError: (err) => setError(errorMessage(err)),
  }));

  const mode = createMutation(() => ({
    mutationFn: (v: { origin: string; mode: Mode }) =>
      unwrap(
        api.POST("/admin/v1/checkout-origins/mode", {
          params: { header: tenantHeader() },
          body: v,
        }),
      ),
    onSuccess: (o) => done(t("checkoutOrigins.switched", { host: checkoutAt(o, o.mode) })),
    onError: (err) => setError(errorMessage(err)),
  }));

  const submit = (e: SubmitEvent) => {
    e.preventDefault();
    const a = action();
    if (a?.kind === "history") history.mutate({ origin: a.origin.origin, attested: attested() });
    if (a?.kind === "mode") mode.mutate({ origin: a.origin.origin, mode: a.to });
  };

  const needsHistory = (o: Origin) => o.mode === "isolated" && o.history === "unknown_or_used";
  const state = (o: Origin): { tone: Tone; label: string } => {
    if (o.mode === "same_origin")
      return { tone: "warning", label: t("checkoutOrigins.checkFirst") };
    if (!origins.data?.same_origin_ready)
      return { tone: "neutral", label: t("checkoutOrigins.notYet") };
    return needsHistory(o)
      ? { tone: "warning", label: t("checkoutOrigins.needsYou") }
      : { tone: "success", label: t("checkoutOrigins.ready") };
  };

  const stays = (o: Origin) =>
    t(
      origins.data?.same_origin_ready ? "checkoutOrigins.staysReady" : "checkoutOrigins.staysLater",
      { host: checkoutAt(o, o.mode) },
    );

  const confirming = () => {
    const a = action();
    return a?.kind === "history" ? a.origin : undefined;
  };
  const switching = () => {
    const a = action();
    return a?.kind === "mode" ? a : undefined;
  };

  const title = () => {
    const a = action();
    if (!a) return "";
    return a.kind === "history"
      ? t("checkoutOrigins.historyTitle", { host: shopHost(a.origin) })
      : t("checkoutOrigins.switchTitle", { host: checkoutAt(a.origin, a.to) });
  };

  return (
    <Show
      when={can("admin")}
      fallback={
        <>
          <PageHeader title={t("checkoutOrigins.title")} />
          <PermissionDenied
            title={t("common.forbiddenTitle")}
            description={t("common.forbiddenDesc")}
          />
        </>
      }
    >
      <PageHeader title={t("checkoutOrigins.title")} description={t("checkoutOrigins.lead")} />
      <QueryState query={origins}>
        {(data) => (
          <>
            <Show
              when={data.items.length > 0}
              fallback={
                <EmptyState
                  icon="earth"
                  title={t("checkoutOrigins.empty")}
                  description={t("checkoutOrigins.emptyDesc")}
                />
              }
            >
              <Card padding="none">
                <ul class="divide-y divide-border">
                  <For each={data.items}>
                    {(o) => (
                      <li class="flex flex-col gap-3 px-4 sm:px-5 py-4">
                        <h2 class="text-base font-semibold wrap-anywhere text-heading">
                          {shopHost(o)}
                        </h2>
                        <dl class="grid gap-x-6 gap-y-3 text-sm @2xl:grid-cols-2 [&_dt]:text-muted-foreground">
                          <div>
                            <dt>{t("checkoutOrigins.usedNow")}</dt>
                            <dd class="font-semibold wrap-anywhere text-heading">
                              {checkoutAt(o, o.mode)}
                            </dd>
                          </div>
                          <div>
                            <dt>
                              {t(
                                o.mode === "isolated" && !data.same_origin_ready
                                  ? "checkoutOrigins.canMoveLater"
                                  : "checkoutOrigins.canMove",
                              )}
                            </dt>
                            <dd class="flex flex-wrap items-center gap-x-2 gap-y-1">
                              <span class="font-semibold wrap-anywhere text-heading">
                                {checkoutAt(o, otherMode(o.mode))}
                              </span>
                              <Badge tone={state(o).tone}>{state(o).label}</Badge>
                            </dd>
                          </div>
                        </dl>
                        <ul class="flex flex-col gap-1.5">
                          <Show
                            when={o.mode === "isolated"}
                            fallback={
                              <Step is="missing">
                                {t("checkoutOrigins.needsDns", { host: checkoutAt(o, "isolated") })}
                              </Step>
                            }
                          >
                            <Step is={data.same_origin_ready ? "done" : "later"}>
                              {t(
                                data.same_origin_ready
                                  ? "checkoutOrigins.platformReady"
                                  : "checkoutOrigins.platformNotReady",
                              )}
                            </Step>
                            <Step is={needsHistory(o) ? "missing" : "done"}>
                              {t(
                                needsHistory(o)
                                  ? "checkoutOrigins.historyNeeded"
                                  : "checkoutOrigins.historyKnown",
                                { host: shopHost(o) },
                              )}
                            </Step>
                          </Show>
                        </ul>
                        <Show when={needsHistory(o)}>
                          <p class="text-sm text-muted-foreground">{stays(o)}</p>
                        </Show>
                        <Show when={can("owner") && needsHistory(o)}>
                          <Button
                            class="self-start"
                            onClick={() => open({ kind: "history", origin: o })}
                          >
                            {t("checkoutOrigins.recordHistory")}
                            <span class="sr-only">: {shopHost(o)}</span>
                          </Button>
                        </Show>
                        <Show
                          when={
                            can("owner") &&
                            (o.mode === "same_origin" ||
                              (data.same_origin_ready && !needsHistory(o)))
                          }
                        >
                          <Button
                            class="self-start"
                            onClick={() => open({ kind: "mode", origin: o, to: otherMode(o.mode) })}
                          >
                            {t("checkoutOrigins.move")}
                            <span class="sr-only">: {checkoutAt(o, otherMode(o.mode))}</span>
                          </Button>
                        </Show>
                        <Collapse
                          summary={
                            <span class="font-normal text-muted-foreground">
                              {t("checkoutOrigins.showDetails")}
                              <span class="sr-only">: {shopHost(o)}</span>
                            </span>
                          }
                        >
                          <dl class="grid grid-cols-[max-content_1fr] gap-x-4 gap-y-1 pb-1 text-sm [&_dt]:text-muted-foreground">
                            <dt>{t("checkoutOrigins.mode")}</dt>
                            <dd>{t(`checkoutOrigins.${o.mode}`)}</dd>
                            <dt>{t("checkoutOrigins.generation")}</dt>
                            <dd class="figures">{o.mode_generation}</dd>
                            <dt>{t("checkoutOrigins.history")}</dt>
                            <dd>{t(`checkoutOrigins.histories.${o.history}`)}</dd>
                            <Show when={o.attestation}>
                              {(a) => (
                                <>
                                  <dt>{t("checkoutOrigins.attestation")}</dt>
                                  <dd class="figures">
                                    {t("checkoutOrigins.attestedAt", {
                                      version: a().version,
                                      at: formatDateTime(a().at),
                                    })}
                                  </dd>
                                </>
                              )}
                            </Show>
                          </dl>
                        </Collapse>
                      </li>
                    )}
                  </For>
                </ul>
              </Card>
            </Show>
            <Show when={!can("owner")}>
              <p class="mt-3 text-sm text-muted-foreground">{t("checkoutOrigins.ownerOnly")}</p>
            </Show>
          </>
        )}
      </QueryState>

      <Dialog open={action() !== null} onOpenChange={(o) => !o && close()} title={title()}>
        <form class="flex flex-col gap-4" onSubmit={submit}>
          <Switch>
            <Match when={confirming()}>
              {(o) => (
                <>
                  <p class="text-sm">{t("checkoutOrigins.historyWhy")}</p>
                  <Show
                    when={o().platform_hostname}
                    fallback={
                      <>
                        <p class="text-sm">
                          {t("checkoutOrigins.historyOwn", { host: shopHost(o()) })}
                        </p>
                        <Checkbox
                          label={t("checkoutOrigins.attestationText")}
                          checked={attested()}
                          onChange={setAttested}
                        />
                      </>
                    }
                  >
                    <p class="text-sm">
                      {t("checkoutOrigins.historyPlatform", { host: shopHost(o()) })}
                    </p>
                  </Show>
                  <p class="text-sm font-semibold text-heading">{stays(o())}</p>
                </>
              )}
            </Match>
            <Match when={switching()}>
              {(a) => (
                <>
                  <Alert tone="warning">{t("checkoutOrigins.restartImpact")}</Alert>
                  <Show when={a().to === "isolated"}>
                    <Alert tone="warning">
                      {t("checkoutOrigins.rollbackDns", {
                        host: checkoutAt(a().origin, "isolated"),
                        origin: shopHost(a().origin),
                      })}
                    </Alert>
                  </Show>
                </>
              )}
            </Match>
          </Switch>
          <Show when={error()}>
            <Alert tone="error">{error()}</Alert>
          </Show>
          <div class="flex flex-wrap justify-end gap-2">
            <Button onClick={close}>{t("common.cancel")}</Button>
            <Show
              when={switching()}
              fallback={
                <Button type="submit" variant="confirm" loading={history.isPending}>
                  {t("checkoutOrigins.recordHistory")}
                </Button>
              }
            >
              <Button type="submit" variant="danger" loading={mode.isPending}>
                {t("checkoutOrigins.move")}
              </Button>
            </Show>
          </div>
        </form>
      </Dialog>
    </Show>
  );
}
