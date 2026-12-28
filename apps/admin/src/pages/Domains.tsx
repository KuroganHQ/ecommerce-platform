import {
  Alert,
  Badge,
  Button,
  Card,
  Dialog,
  type MenuItem,
  SelectField,
  showToast,
  TextField,
  type Tone,
} from "@platform/ui";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, For, Index, on, Show } from "solid-js";
import { PageHeader, QueryState, showSection } from "../components/Page.tsx";
import { RowMenu } from "../components/Row.tsx";
import { errorMessage, formatDateTime, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import {
  checkProgress,
  explain,
  hostnameOf,
  leadsTo,
  mainOf,
  needsSetup,
  pollEvery,
  proven,
  unconnectedBareName,
} from "../lib/domains.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { useMarkets } from "../lib/queries.ts";

type Domain = Schemas["ShopDomain"];
type Action = { kind: "main" | "remove"; host: string };

const STATE: Record<Domain["state"], Tone> = {
  waiting_dns: "turn",
  waiting_certificate: "info",
  working: "success",
};
const RECORD: Record<Schemas["RecordStatus"], Tone> = {
  unchecked: "neutral",
  ok: "success",
  missing: "turn",
  other: "error",
};

const headingId = (host: string) => `domain-${host}`;

export default function Domains() {
  const qc = useQueryClient();
  const { can } = useMembership();
  const markets = useMarkets();
  const [adding, setAdding] = createSignal(false);
  const [hostname, setHostname] = createSignal("");
  const [market, setMarket] = createSignal("");
  const [action, setAction] = createSignal<Action>();
  const [shown, setShown] = createSignal<Action>();
  const [error, setError] = createSignal<string>();
  const [checkError, setCheckError] = createSignal<{ host: string; text: string }>();
  const [news, setNews] = createSignal("");

  const query = createQuery(() => ({
    queryKey: tenantKey("domains"),
    queryFn: () => unwrap(api.GET("/admin/v1/domains", { params: { header: tenantHeader() } })),
    refetchInterval: ({ state }) => pollEvery(state.data?.items ?? [], Date.now()),
  }));
  const items = () => query.data?.items ?? [];
  const domain = (host: string) => items().find((d) => d.hostname === host);
  const label = (d: Domain) =>
    t(d.unavailable ? "domains.unavailable" : `domains.state_${d.state}`);

  createEffect(
    on(items, (now, before) => {
      for (const d of now) {
        const was = before?.find((b) => b.hostname === d.hostname);
        if (was && label(was) !== label(d)) setNews(`${d.hostname}: ${label(d)}`);
      }
    }),
  );

  const refresh = () => qc.invalidateQueries({ queryKey: tenantKey("domains") });
  const toast = (title: string) => showToast({ title, closeLabel: t("common.close") });

  const add = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.POST("/admin/v1/domains", {
          params: { header: tenantHeader() },
          body: {
            market_id: market() || (markets.data?.items[0]?.id ?? ""),
            hostname: hostnameOf(hostname()),
          },
        }),
      ),
    onSuccess: async (d) => {
      await refresh();
      setAdding(false);
      focusAfterDialog(headingId(d.hostname));
    },
    onError: (err) => setError(errorMessage(err)),
  }));

  const check = createMutation(() => ({
    mutationFn: (host: string) =>
      unwrap(
        api.POST("/admin/v1/domains/{hostname}/check", {
          params: { header: tenantHeader(), path: { hostname: host } },
        }),
      ),
    onSuccess: async () => {
      await refresh();
      toast(t("domains.checkStarted"));
    },
    onError: (err, host) => setCheckError({ host, text: errorMessage(err) }),
  }));

  const act = createMutation(() => ({
    mutationFn: async (a: Action) => {
      const params = { header: tenantHeader(), path: { hostname: a.host } };
      if (a.kind === "main")
        await unwrap(api.POST("/admin/v1/domains/{hostname}/main", { params }));
      else await unwrap(api.DELETE("/admin/v1/domains/{hostname}", { params }));
    },
    onSuccess: async (_, a) => {
      await refresh();
      setAction(undefined);
      toast(t(a.kind === "main" ? "domains.madeMain" : "domains.removed", { host: a.host }));
      focusAfterDialog(a.kind === "main" ? headingId(a.host) : "domains-list");
    },
    onError: (err) => setError(errorMessage(err)),
  }));

  const focusAfterDialog = (id: string) => setTimeout(() => showSection(id));

  const open = (a: Action) => {
    setError(undefined);
    setShown(a);
    setAction(a);
  };
  const openAdd = () => {
    setError(undefined);
    setHostname("");
    setMarket(markets.data?.items.find((m) => m.is_default)?.id ?? "");
    setAdding(true);
  };
  const checkNow = (host: string) => {
    if (check.isPending) return;
    setCheckError(undefined);
    check.mutate(host);
  };
  const submitAdd = (e: SubmitEvent) => {
    e.preventDefault();
    if (add.isPending) return;
    setError(undefined);
    add.mutate();
  };
  const confirm = () => {
    const a = action();
    if (!a || act.isPending) return;
    setError(undefined);
    act.mutate(a);
  };

  const menu = (d: Domain): MenuItem[] => [
    {
      label: t("domains.remove"),
      icon: "remove",
      danger: true,
      onSelect: () => open({ kind: "remove", host: d.hostname }),
    },
  ];

  const confirmText = (a: Action): string[] => {
    const d = domain(a.host);
    if (a.kind === "main")
      return [
        t("domains.mainMoves", { host: a.host }),
        t("domains.mainLinks"),
        t("domains.mainCarts"),
      ];
    if (!d || d.unavailable || !proven(d)) return [t("domains.removeUnproven")];
    const others = items().filter((o) => o.market_id === d.market_id && o !== d && proven(o));
    const platform = others.every((o) => o.is_platform) ? others[0] : undefined;
    return [
      t("domains.removeStops", { host: a.host }),
      ...(d.is_main && platform ? [t("domains.removeMain", { host: platform.hostname })] : []),
    ];
  };

  const copy = async (value: string) => {
    try {
      await navigator.clipboard.writeText(value);
      toast(t("domains.copied"));
    } catch {
      toast(t("domains.copyFailed"));
    }
  };

  const Copyable = (props: { value: string; label: string }) => (
    <dd class="flex min-w-0 items-start gap-1">
      <span class="min-w-0 flex-1 pt-0.5 font-mono text-xs leading-5 wrap-anywhere text-heading">
        {props.value}
      </span>
      <Button
        category="tertiary"
        size="small"
        aria-label={`${t("domains.copy")}: ${props.label}`}
        onClick={() => copy(props.value)}
      >
        {t("domains.copy")}
      </Button>
    </dd>
  );

  const Records = (props: { domain: Domain }) => (
    <ul class="flex flex-col gap-3" aria-label={t("domains.records")}>
      <Index each={props.domain.records}>
        {(r) => (
          <li class="rounded-md border border-border p-3">
            <div class="flex flex-wrap items-center gap-2">
              <span class="text-sm font-semibold text-heading">
                {t(`domains.purpose_${r().purpose}`)}
              </span>
              <Badge tone={RECORD[r().status]}>{t(`domains.record_${r().status}`)}</Badge>
            </div>
            <dl class="mt-2 grid grid-cols-[max-content_minmax(0,1fr)] gap-x-4 gap-y-1 text-sm [&_dt]:pt-0.5 [&_dt]:text-muted-foreground">
              <dt>{t("domains.type")}</dt>
              <dd class="pt-0.5 font-mono text-xs leading-5 text-heading">{r().type}</dd>
              <dt>{t("domains.name")}</dt>
              <Copyable value={r().name} label={`${r().type} ${t("domains.name")}`} />
              <dt>{t("domains.value")}</dt>
              <Copyable value={r().value} label={`${r().type} ${t("domains.value")}`} />
            </dl>
            <Show when={r().status === "other"}>
              <p class="mt-2 text-sm wrap-anywhere">
                {t("domains.found", { values: r().found.join(", ") })}
              </p>
            </Show>
          </li>
        )}
      </Index>
    </ul>
  );

  const Row = (props: { host: string }) => (
    <Show when={domain(props.host)}>
      {(d) => (
        <li class="flex flex-col gap-3 px-4 sm:px-5 py-4">
          <div class="flex items-start gap-2">
            <div class="flex min-w-0 flex-1 flex-wrap items-center gap-2">
              <h3
                id={headingId(props.host)}
                class="text-base font-semibold wrap-anywhere text-heading"
              >
                {props.host}
              </h3>
              <Badge tone={d().unavailable ? "error" : STATE[d().state]}>{label(d())}</Badge>
              <Show when={d().is_main}>
                <Badge tone="neutral">{t("domains.main")}</Badge>
              </Show>
            </div>
            <Show when={can("owner") && !d().is_platform}>
              <RowMenu name={props.host} items={menu(d())} />
            </Show>
          </div>
          <p class="text-sm wrap-anywhere">
            {t(`domains.${explain(d(), items())}`, {
              main: leadsTo(d(), items()) ?? mainOf(d(), items())?.hostname ?? "",
            })}
          </p>
          <Show when={needsSetup(d())}>
            <Records domain={d()} />
            <p class="text-sm text-muted-foreground">{t("domains.shortNames")}</p>
            <Show when={unconnectedBareName(d(), items())}>
              {(bare) => (
                <p class="text-sm wrap-anywhere text-muted-foreground">
                  {t("domains.forward", { bare: bare(), host: props.host })}
                </p>
              )}
            </Show>
          </Show>
          <Show when={!d().is_platform && !d().unavailable}>
            <p class="text-sm text-muted-foreground">
              {t(`domains.${checkProgress(d(), query.dataUpdatedAt)}`, {
                at: d().checked_at ? formatDateTime(d().checked_at ?? "") : "",
                next: d().next_check_at ? formatDateTime(d().next_check_at ?? "") : "",
              })}
            </p>
          </Show>
          <Show when={checkError()?.host === props.host && checkError()}>
            {(e) => <Alert tone="error">{e().text}</Alert>}
          </Show>
          <Show when={can("owner") && !d().unavailable}>
            <div class="flex flex-wrap gap-2 empty:hidden">
              <Show when={d().state === "working" && !d().is_main}>
                <Button onClick={() => open({ kind: "main", host: props.host })}>
                  {t("domains.makeMain")}
                  <span class="sr-only">: {props.host}</span>
                </Button>
              </Show>
              <Show when={!d().is_platform}>
                <Button onClick={() => checkNow(props.host)}>
                  {t("domains.checkNow")}
                  <span class="sr-only">: {props.host}</span>
                </Button>
              </Show>
            </div>
          </Show>
        </li>
      )}
    </Show>
  );

  const hosts = (marketId: string) =>
    items()
      .filter((d) => d.market_id === marketId)
      .map((d) => d.hostname);

  return (
    <>
      <PageHeader
        title={t("domains.title")}
        description={can("owner") ? t("domains.lead") : t("domains.ownerOnly")}
        actions={
          <Show when={can("owner")}>
            <Button variant="confirm" icon="plus" onClick={openAdd}>
              {t("domains.add")}
            </Button>
          </Show>
        }
      />
      <p class="sr-only" role="status">
        {news()}
      </p>
      <h2 id="domains-list" class="sr-only">
        {t("domains.list")}
      </h2>
      <Show
        when={query.data && markets.data}
        fallback={<QueryState query={query.data ? markets : query}>{() => null}</QueryState>}
      >
        <div class="flex flex-col gap-4">
          <For each={markets.data?.items.map((m) => m.id)}>
            {(id) => (
              <Card padding="none" title={markets.data?.items.find((m) => m.id === id)?.name}>
                <Show
                  when={hosts(id).length > 0}
                  fallback={<p class="px-4 sm:px-5 py-4 text-sm">{t("domains.none")}</p>}
                >
                  <ul class="divide-y divide-border">
                    <For each={hosts(id)}>{(host) => <Row host={host} />}</For>
                  </ul>
                </Show>
              </Card>
            )}
          </For>
        </div>
      </Show>

      <Dialog open={adding()} onOpenChange={setAdding} title={t("domains.add")}>
        <form class="flex flex-col gap-4" onSubmit={submitAdd}>
          <TextField
            label={t("domains.hostname")}
            description={t("domains.hostnameHint")}
            value={hostname()}
            onChange={setHostname}
            placeholder="www.example.cz"
            required
            maxLength={300}
          />
          <Show when={(markets.data?.items.length ?? 0) > 1}>
            <SelectField
              label={t("domains.market")}
              value={market()}
              options={(markets.data?.items ?? []).map((m) => ({ value: m.id, label: m.name }))}
              onChange={setMarket}
            />
          </Show>
          <Show when={error()}>
            <Alert tone="error">{error()}</Alert>
          </Show>
          <div class="flex justify-end gap-2">
            <Button onClick={() => setAdding(false)}>{t("common.cancel")}</Button>
            <Button type="submit" variant="confirm" aria-busy={add.isPending || undefined}>
              {t("domains.addSubmit")}
            </Button>
          </div>
        </form>
      </Dialog>

      <Dialog
        open={action() !== undefined}
        onOpenChange={(o) => !o && setAction(undefined)}
        title={t(shown()?.kind === "remove" ? "domains.removeTitle" : "domains.mainTitle", {
          host: shown()?.host ?? "",
        })}
        size="sm"
        footer={
          <>
            <Button onClick={() => setAction(undefined)}>{t("common.cancel")}</Button>
            <Button
              variant={shown()?.kind === "remove" ? "danger" : "confirm"}
              aria-busy={act.isPending || undefined}
              onClick={confirm}
            >
              {t(shown()?.kind === "remove" ? "domains.remove" : "domains.makeMain")}
            </Button>
          </>
        }
      >
        <Show when={action()}>
          {(a) => (
            <For each={confirmText(a())}>
              {(line) => <p class="text-sm wrap-anywhere">{line}</p>}
            </For>
          )}
        </Show>
        <Show when={error()}>
          <Alert tone="error">{error()}</Alert>
        </Show>
      </Dialog>
    </>
  );
}
