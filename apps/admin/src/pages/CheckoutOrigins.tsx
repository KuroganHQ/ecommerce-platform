import {
  Alert,
  Button,
  Card,
  Checkbox,
  Collapse,
  Dialog,
  EmptyState,
  PermissionDenied,
  showToast,
} from "@platform/ui";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, Match, Show, Switch } from "solid-js";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { errorMessage, formatDateTime, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";

type Origin = Schemas["CheckoutOrigin"];
type Mode = Schemas["CheckoutMode"];

type Action = { kind: "history"; origin: Origin } | { kind: "mode"; origin: Origin; to: Mode };

const ATTESTATION_VERSION = 1;

const otherMode = (m: Mode): Mode => (m === "isolated" ? "same_origin" : "isolated");
const checkoutHost = (origin: string) => `checkout.${new URL(origin).host}`;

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
    onSuccess: (o) => done(t("checkoutOrigins.historyRecorded", { origin: o.origin })),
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
    onSuccess: (o) => done(t(`checkoutOrigins.switched.${o.mode}`, { origin: o.origin })),
    onError: (err) => setError(errorMessage(err)),
  }));

  const submit = (e: SubmitEvent) => {
    e.preventDefault();
    const a = action();
    if (a?.kind === "history") history.mutate({ origin: a.origin.origin, attested: attested() });
    if (a?.kind === "mode") mode.mutate({ origin: a.origin.origin, mode: a.to });
  };

  const needsHistory = (o: Origin) => o.mode === "isolated" && o.history === "unknown_or_used";

  const switching = () => {
    const a = action();
    return a?.kind === "mode" ? a : undefined;
  };

  const title = () => {
    const a = action();
    if (!a) return "";
    return a.kind === "history"
      ? t("checkoutOrigins.historyTitle", { origin: a.origin.origin })
      : t(`checkoutOrigins.switchTitle.${a.to}`, {
          origin: a.origin.origin,
          host: checkoutHost(a.origin.origin),
        });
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
                      <li class="flex flex-col gap-1 px-4 py-3">
                        <div class="flex flex-col items-start justify-between gap-x-4 gap-y-2 @2xl:flex-row @2xl:items-center">
                          <div class="min-w-0">
                            <h2 class="text-sm font-semibold wrap-anywhere text-heading">
                              {o.origin}
                            </h2>
                            <p class="text-sm wrap-anywhere">
                              {t(`checkoutOrigins.sentence.${o.mode}`, {
                                host: checkoutHost(o.origin),
                              })}
                            </p>
                            <Show when={needsHistory(o)}>
                              <p class="text-sm text-muted-foreground">
                                {t("checkoutOrigins.historyNeeded")}
                              </p>
                            </Show>
                          </div>
                          <Show when={can("owner")}>
                            <Show
                              when={needsHistory(o)}
                              fallback={
                                <div class="flex flex-col items-start gap-1 @2xl:items-end">
                                  <Button
                                    size="small"
                                    onClick={() =>
                                      open({ kind: "mode", origin: o, to: otherMode(o.mode) })
                                    }
                                  >
                                    {t(`checkoutOrigins.switchTo.${otherMode(o.mode)}`)}
                                    <span class="sr-only">: {o.origin}</span>
                                  </Button>
                                  <Show when={o.mode === "same_origin"}>
                                    <span class="text-xs wrap-anywhere text-muted-foreground">
                                      {checkoutHost(o.origin)}
                                    </span>
                                  </Show>
                                </div>
                              }
                            >
                              <Button
                                size="small"
                                onClick={() => open({ kind: "history", origin: o })}
                              >
                                {t("checkoutOrigins.recordHistory")}
                                <span class="sr-only">: {o.origin}</span>
                              </Button>
                            </Show>
                          </Show>
                        </div>
                        <Collapse
                          summary={
                            <span class="font-normal text-muted-foreground">
                              {t("checkoutOrigins.showDetails")}
                              <span class="sr-only">: {o.origin}</span>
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
            <Match when={action()?.kind === "history"}>
              <p class="text-sm">{t("checkoutOrigins.historyLead")}</p>
              <Checkbox
                label={t("checkoutOrigins.attestationText")}
                description={t("checkoutOrigins.attestationHint")}
                checked={attested()}
                onChange={setAttested}
              />
            </Match>
            <Match when={switching()}>
              {(a) => (
                <>
                  <Alert tone="warning">{t("checkoutOrigins.restartImpact")}</Alert>
                  <Show when={a().to === "isolated"}>
                    <Alert tone="warning">
                      {t("checkoutOrigins.rollbackDns", {
                        host: checkoutHost(a().origin.origin),
                        origin: a().origin.origin,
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
              {(a) => (
                <Button type="submit" variant="danger" loading={mode.isPending}>
                  {t(`checkoutOrigins.switchTo.${a().to}`)}
                </Button>
              )}
            </Show>
          </div>
        </form>
      </Dialog>
    </Show>
  );
}
