import {
  Alert,
  Badge,
  Button,
  Card,
  ConfirmDialog,
  linkClass,
  SelectField,
  showToast,
  TextField,
  type Tone,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { errorMessage, formatDate, formatDateTime, locale, t } from "../i18n/index.ts";
import { formatNumber } from "../lib/analytics.ts";
import { ApiError, api, type Schemas, tenantHeader, tenantId, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";

type State = Schemas["EcomailState"];
type Check = Schemas["EcomailCheck"];
type Work = "key" | "check" | "list" | "switch" | "end" | "endNow";

const INSTRUCTIONS = "https://support.ecomail.cz/cs/articles/2409134-odhlaseni-a-smazani-kontaktu";

const refusedField = (error: unknown) => (error instanceof ApiError ? error.field : undefined);

function badge(state: State): { tone: Tone; label: string } {
  if (!state.connected) return { tone: "neutral", label: t("ecomail.notConnected") };
  if (state.ends_by) return { tone: "info", label: t("ecomail.ending") };
  if (!state.enabled) return { tone: "neutral", label: t("ecomail.off") };
  if (state.problem && state.problem !== "asked_to_wait")
    return { tone: "error", label: t("ecomail.failing") };
  return { tone: "success", label: t("ecomail.on") };
}

export default function Ecomail() {
  const { can } = useMembership();
  const query = createQuery(() => ({
    queryKey: tenantKey("ecomail"),
    queryFn: () => unwrap(api.GET("/admin/v1/ecomail", { params: { header: tenantHeader() } })),
    refetchInterval: 15_000,
  }));
  return (
    <div class="max-w-3xl">
      <PageHeader title={t("ecomail.title")} description={t("ecomail.lead")} />
      <Show when={!can("admin")}>
        <Alert tone="info" class="mb-4">
          {t("ecomail.adminOnly")}
        </Alert>
      </Show>
      <Show when={query.data} fallback={<QueryState query={query}>{() => null}</QueryState>}>
        {(state) => (
          <Show when={tenantId()} keyed>
            {(_shop) => (
              <div class="grid gap-4">
                <Connection state={state()} editable={can("admin")} />
                <Show when={state().by_hand_total}>
                  <ByHand state={state()} editable={can("admin")} />
                </Show>
                <Show when={state().list}>
                  <Exchange state={state()} />
                </Show>
                <Show when={state().list && !state().ends_by && state().callback_url}>
                  {(address) => <Webhook address={address()} />}
                </Show>
              </div>
            )}
          </Show>
        )}
      </Show>
    </div>
  );
}

function Connection(props: { state: State; editable: boolean }) {
  const qc = useQueryClient();
  const queryKey = tenantKey("ecomail");
  const params = { header: tenantHeader() };
  const [key, setKey] = createSignal("");
  const [checked, setChecked] = createSignal<Check>();
  const [list, setList] = createSignal("");
  const [asking, setAsking] = createSignal<"switchOff" | "end" | "endNow">();

  const save = async (body: Schemas["EcomailUpdate"]) => {
    const saved = await unwrap(api.PATCH("/admin/v1/ecomail", { params, body }));
    await qc.cancelQueries({ queryKey });
    qc.setQueryData(queryKey, saved);
  };
  const check = async () => {
    setChecked(await unwrap(api.POST("/admin/v1/ecomail/check", { params })));
  };
  const end = async (now: boolean) => {
    const query = { now };
    await unwrap(api.DELETE("/admin/v1/ecomail", { params: { ...params, query } }));
    setChecked(undefined);
    setList("");
    await qc.invalidateQueries({ queryKey });
  };
  const steps: Record<Work, () => Promise<void>> = {
    key: async () => {
      await save({ key: key() });
      setKey("");
      await check();
    },
    check,
    list: async () => {
      await save({ list_id: Number(list()) });
      showToast({ title: t("ecomail.listSaved"), closeLabel: t("common.close") });
    },
    switch: () => save({ enabled: !props.state.enabled }),
    end: () => end(false),
    endNow: () => end(true),
  };
  const work = createMutation(() => ({
    mutationFn: (step: Work) => steps[step](),
    onSettled: () => void qc.invalidateQueries({ queryKey }),
  }));
  const busy = (step: Work) => work.isPending && work.variables === step;
  const lists = () => checked()?.lists ?? [];

  return (
    <Card
      labelledBy="ecomail-connection"
      title={t("ecomail.connection")}
      actions={<Badge tone={badge(props.state).tone}>{badge(props.state).label}</Badge>}
    >
      <div class="flex flex-col items-start gap-4">
        <Show when={props.state.connected}>
          <dl class="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-2 text-sm [&_dt]:text-muted-foreground">
            <dt>{t("ecomail.key")}</dt>
            <dd>{t("ecomail.keyEnds", { hint: props.state.key_hint ?? "" })}</dd>
            <dt>{t("ecomail.list")}</dt>
            <dd class="wrap-anywhere">{props.state.list?.name ?? t("ecomail.noList")}</dd>
          </dl>
        </Show>
        <Show when={props.editable && !props.state.connected}>
          <form
            class="flex w-full max-w-md flex-col items-start gap-4"
            onSubmit={(e) => {
              e.preventDefault();
              work.mutate("key");
            }}
          >
            <TextField
              class="w-full"
              type="password"
              autocomplete="new-password"
              label={t("ecomail.apiKey")}
              description={t("ecomail.apiKeyHint")}
              required
              readOnly={work.isPending}
              value={key()}
              onChange={setKey}
              error={refusedField(work.error) === "key" ? errorMessage(work.error) : undefined}
            />
            <Button type="submit" variant="confirm" loading={busy("key")}>
              {t("ecomail.saveKey")}
            </Button>
          </form>
        </Show>
        <Show when={work.error && refusedField(work.error) !== "key"}>
          <Alert tone="error">{errorMessage(work.error)}</Alert>
        </Show>
        <Show when={checked()?.result} keyed>
          {(result) => (
            <Alert
              live
              tone={result === "passed" ? "success" : result === "refused" ? "error" : "warning"}
            >
              {t(`ecomail.check_${result}`)}
            </Alert>
          )}
        </Show>
        <Show when={props.editable && !props.state.list && lists().length}>
          <form
            class="flex w-full max-w-md flex-col items-start gap-4"
            onSubmit={(e) => {
              e.preventDefault();
              work.mutate("list");
            }}
          >
            <SelectField
              class="w-full"
              label={t("ecomail.chooseList")}
              description={t("ecomail.chooseListHint")}
              required
              disabled={work.isPending}
              value={list()}
              options={[
                { value: "", label: t("ecomail.noList") },
                ...lists().map((l) => ({ value: String(l.id), label: l.name })),
              ]}
              onChange={setList}
            />
            <Button type="submit" variant="confirm" loading={busy("list")} disabled={!list()}>
              {t("ecomail.saveList")}
            </Button>
          </form>
        </Show>
        <Show when={props.state.ends_by}>
          {(at) => (
            <Alert tone="info" title={t("ecomail.endingTitle")}>
              <p>{t("ecomail.endingDesc", { at: formatDateTime(at()) })}</p>
              <Show when={props.editable}>
                <Button class="mt-3" loading={busy("endNow")} onClick={() => setAsking("endNow")}>
                  {t("ecomail.endNow")}
                </Button>
              </Show>
            </Alert>
          )}
        </Show>
        <Show when={props.editable && props.state.connected && !props.state.ends_by}>
          <Show when={props.state.list && !props.state.enabled}>
            <p class="text-sm">{t("ecomail.switchOnHint")}</p>
          </Show>
          <div class="flex flex-wrap gap-2">
            <Show when={props.state.list}>
              <Button
                variant={props.state.enabled ? "default" : "confirm"}
                loading={busy("switch")}
                onClick={() =>
                  props.state.enabled ? setAsking("switchOff") : work.mutate("switch")
                }
              >
                {t(props.state.enabled ? "ecomail.switchOff" : "ecomail.switchOn")}
              </Button>
            </Show>
            <Button
              category="tertiary"
              icon="retry"
              loading={busy("check")}
              onClick={() => work.mutate("check")}
            >
              {t("ecomail.checkConnection")}
            </Button>
            <Button
              category="tertiary"
              icon="disconnect"
              loading={busy("end")}
              onClick={() => setAsking("end")}
            >
              {t("ecomail.end")}
            </Button>
          </div>
        </Show>
      </div>
      <ConfirmDialog
        open={asking() !== undefined}
        onOpenChange={(on) => !on && setAsking(undefined)}
        title={t(`ecomail.${asking() ?? "end"}Title`)}
        description={t(`ecomail.${asking() ?? "end"}Desc`)}
        confirmLabel={t(`ecomail.${asking() ?? "end"}`)}
        cancelLabel={t("common.cancel")}
        danger
        onConfirm={() => {
          const step = asking();
          setAsking(undefined);
          if (step) work.mutate(step === "switchOff" ? "switch" : step);
        }}
      />
    </Card>
  );
}

function whereByHand(person: State["by_hand"][number]): string {
  const from = formatDate(person.connected_from);
  const to = person.connected_to ? formatDate(person.connected_to) : t("ecomail.byHandNow");
  const list = person.list ?? t("ecomail.noList");
  return t("ecomail.byHandWhere", { list, from, to, hint: person.key_hint });
}

function ByHand(props: { state: State; editable: boolean }) {
  const qc = useQueryClient();
  const queryKey = tenantKey("ecomail");
  const done = createMutation(() => ({
    mutationFn: async (id: string) => {
      const params = { path: { id }, header: tenantHeader() };
      await unwrap(api.DELETE("/admin/v1/ecomail/by-hand/{id}", { params }));
    },
    onSettled: () => qc.invalidateQueries({ queryKey }),
  }));
  return (
    <Alert
      tone="turn"
      title={t("ecomail.byHand", { count: formatNumber(props.state.by_hand_total, locale()) })}
    >
      <p>
        {t("ecomail.byHandDesc")}{" "}
        <a class={linkClass} href={INSTRUCTIONS} target="_blank" rel="noreferrer">
          {t("ecomail.byHandHelp")}
        </a>
      </p>
      <Show when={done.error}>{(error) => <p class="mt-2">{errorMessage(error())}</p>}</Show>
      <ul class="mt-2 divide-y divide-border">
        <For each={props.state.by_hand}>
          {(person) => (
            <li class="flex flex-wrap items-center justify-between gap-2 py-2">
              <div class="min-w-0 flex-1 basis-64 wrap-anywhere">
                <p class="font-medium">
                  {t(`ecomail.byHand_${person.what}`, { email: person.email })}
                </p>
                <p>{whereByHand(person)}</p>
              </div>
              <Show when={props.editable}>
                <Button
                  size="small"
                  aria-label={t("ecomail.byHandDoneFor", { email: person.email })}
                  loading={done.isPending && done.variables === person.id}
                  onClick={() => done.mutate(person.id)}
                >
                  {t("ecomail.byHandDone")}
                </Button>
              </Show>
            </li>
          )}
        </For>
      </ul>
    </Alert>
  );
}

function Exchange(props: { state: State }) {
  const when = (at: string | null | undefined) => (at ? formatDateTime(at) : t("ecomail.never"));
  return (
    <Card labelledBy="ecomail-exchange" title={t("ecomail.exchange")}>
      <div class="flex flex-col gap-4 text-sm">
        <Show when={(props.state.enabled || !!props.state.ends_by) && props.state.problem} keyed>
          {(problem) => (
            <Alert
              tone={problem === "asked_to_wait" ? "warning" : "error"}
              title={t(`ecomail.problem_${problem}`)}
            >
              {t(`ecomail.advice_${problem}`)}{" "}
              {t("ecomail.problemAt", { at: when(props.state.problem_at) })}
            </Alert>
          )}
        </Show>
        <dl class="grid grid-cols-2 gap-x-4 gap-y-2 [&_dt]:text-muted-foreground">
          <dt>{t("ecomail.workedAt")}</dt>
          <dd>{when(props.state.worked_at)}</dd>
          <dt>{t("ecomail.sent")}</dt>
          <dd class="figures">{formatNumber(props.state.sent, locale())}</dd>
          <dt>{t("ecomail.waiting")}</dt>
          <dd class="figures">{formatNumber(props.state.waiting, locale())}</dd>
          <Show when={props.state.erasures_waiting}>
            <dt>{t("ecomail.erasuresWaiting")}</dt>
            <dd class="figures">{formatNumber(props.state.erasures_waiting, locale())}</dd>
          </Show>
        </dl>
        <Show when={props.state.refused_total}>
          <Alert
            tone="warning"
            title={t("ecomail.refused", {
              count: formatNumber(props.state.refused_total, locale()),
            })}
          >
            <p>{t("ecomail.refusedAdvice")}</p>
            <ul class="mt-2 list-disc pl-5">
              <For each={props.state.refused}>
                {(r) => (
                  <li class="wrap-anywhere">
                    {r.email} ({formatDateTime(r.at)})
                  </li>
                )}
              </For>
            </ul>
          </Alert>
        </Show>
        <ul class="list-disc space-y-1 pl-5 text-muted-foreground">
          <li>{t("ecomail.ruleConfirmed")}</li>
          <li>{t("ecomail.ruleLeaving")}</li>
          <li>{t("ecomail.ruleNoConsent")}</li>
          <li>{t("ecomail.ruleErase")}</li>
        </ul>
        <A class={`w-fit ${linkClass}`} href="/marketing/subscribers">
          {t("marketing.subscribers")}
        </A>
      </div>
    </Card>
  );
}

function Webhook(props: { address: string }) {
  const copy = () =>
    navigator.clipboard.writeText(props.address).then(
      () => showToast({ title: t("ecomail.copied"), closeLabel: t("common.close") }),
      () =>
        showToast({
          title: t("webhooks.copyFailed"),
          tone: "error",
          closeLabel: t("common.close"),
        }),
    );
  return (
    <Card
      labelledBy="ecomail-webhook"
      title={t("ecomail.webhook")}
      description={t("ecomail.webhookDesc")}
    >
      <div class="flex flex-col items-start gap-3 text-sm">
        <code class="select-all break-all">{props.address}</code>
        <Button size="small" icon="copy" onClick={() => void copy()}>
          {t("ecomail.copyAddress")}
        </Button>
      </div>
    </Card>
  );
}
