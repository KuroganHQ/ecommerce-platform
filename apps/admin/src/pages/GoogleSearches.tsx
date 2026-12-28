import {
  Alert,
  Badge,
  Button,
  Card,
  ConfirmDialog,
  EmptyState,
  linkClass,
  Spinner,
  showToast,
  TextField,
  Th,
  tableClass,
  tdClass,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, Match, Show, Switch } from "solid-js";
import { ProposalCard } from "../components/assistant/ProposalCard.tsx";
import { PageHeader, QueryState, showSection } from "../components/Page.tsx";
import {
  errorMessage,
  formatDate,
  formatDateTime,
  languageName,
  locale,
  plural,
  t,
} from "../i18n/index.ts";
import { formatNumber } from "../lib/analytics.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { announcement, panelOpen } from "../lib/assistant.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { readable, recordHref, STATE_TONES, stateOf } from "../lib/search-console.ts";
import NotFound from "./NotFound.tsx";

type State = Schemas["SearchConsoleState"];
type Connection = Schemas["SearchConsoleConnection"];
type Report = Schemas["SearchConsoleReport"];
type Page = Schemas["SearchConsolePage"];

const GOOGLE = "https://search.google.com/search-console";
const FIRST_READ_POLL_MS = 3000;
const toast = (title: string) => showToast({ title, closeLabel: t("common.close") });
const params = () => ({ params: { header: tenantHeader() } });

function useConnect(onDone: () => void) {
  const qc = useQueryClient();
  const [error, setError] = createSignal<string>();
  const connect = createMutation(() => ({
    mutationFn: (property: string) =>
      unwrap(api.PUT("/admin/v1/search-console", { ...params(), body: { property } })),
    onMutate: () => setError(undefined),
    onSuccess: (state) => {
      qc.setQueryData(tenantKey("search-console"), state);
      toast(t("searchConsole.checked"));
      onDone();
    },
    onError: (err) => setError(errorMessage(err)),
  }));
  return { connect, error };
}

function ConnectCard(props: { state: State }) {
  const host = () => props.state.hosts[0] ?? "";
  const example = () => `https://${host()}/`;
  const [property, setProperty] = createSignal(example());
  const { connect, error } = useConnect(() => setTimeout(() => showSection("search-console")));
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(props.state.account);
      toast(t("searchConsole.copied"));
    } catch (err) {
      toast(errorMessage(err));
    }
  };
  return (
    <Card
      labelledBy="search-console-connect"
      title={t("searchConsole.connectTitle")}
      description={t("searchConsole.connectHint")}
    >
      <form
        class="flex max-w-2xl flex-col gap-5"
        onSubmit={(e) => {
          e.preventDefault();
          connect.mutate(property());
        }}
      >
        <ol class="flex list-decimal flex-col gap-3 pl-5 text-sm">
          <li>
            {t("searchConsole.step1")}{" "}
            <a href={GOOGLE} target="_blank" rel="noopener noreferrer" class={linkClass}>
              {t("searchConsole.openGoogle")}
              <span class="sr-only"> ({t("searchConsole.newWindow")})</span>
            </a>
          </li>
          <li>{t("searchConsole.step2")}</li>
          <li>
            {t("searchConsole.step3")}
            <span class="mt-1 flex items-center gap-2 rounded-md bg-subtle py-1 pr-1 pl-3">
              <span class="min-w-0 flex-1 font-mono text-sm wrap-anywhere">
                {props.state.account}
              </span>
              <Button
                iconOnly
                category="tertiary"
                icon="copy"
                aria-label={t("searchConsole.copy")}
                onClick={() => void copy()}
              />
            </span>
          </li>
          <li>{t("searchConsole.step4")}</li>
        </ol>
        <Show when={error()}>
          <Alert tone="error">{error()}</Alert>
        </Show>
        <TextField
          label={t("searchConsole.property")}
          description={t("searchConsole.propertyHelp", {
            example: example(),
            domain: host().replace(/^www\./, ""),
          })}
          required
          autocomplete="off"
          maxLength={500}
          value={property()}
          onChange={setProperty}
        />
        <p class="text-sm text-muted-foreground">{t("searchConsole.promise")}</p>
        <div>
          <Button type="submit" variant="confirm" loading={connect.isPending}>
            {t("searchConsole.connect")}
          </Button>
        </div>
      </form>
    </Card>
  );
}

function ConnectionCard(props: { connection: Connection; account: string; admin: boolean }) {
  const qc = useQueryClient();
  const [asking, setAsking] = createSignal(false);
  const { connect, error } = useConnect(() => {});
  const [failure, setFailure] = createSignal<string>();
  const state = () => stateOf(props.connection);
  const disconnect = createMutation(() => ({
    mutationFn: async () => {
      const res = await api.DELETE("/admin/v1/search-console", params());
      if (res.error) await unwrap(Promise.resolve(res));
    },
    onSuccess: async () => {
      setAsking(false);
      await qc.invalidateQueries({ queryKey: tenantKey("search-console") });
      toast(t("searchConsole.disconnected"));
      setTimeout(() => showSection("search-console-connect"));
    },
    onError: (err) => {
      setAsking(false);
      setFailure(errorMessage(err));
    },
  }));
  return (
    <Card
      labelledBy="search-console"
      title={<span class="wrap-anywhere">{readable(props.connection.property)}</span>}
      actions={<Badge tone={STATE_TONES[state()]}>{t(`searchConsole.${state()}`)}</Badge>}
      footer={
        <Show when={props.admin}>
          <Button
            loading={connect.isPending}
            onClick={() => connect.mutate(props.connection.property)}
          >
            {t("searchConsole.checkAgain")}
          </Button>
          <Button category="tertiary" onClick={() => setAsking(true)}>
            {t("searchConsole.disconnect")}
          </Button>
        </Show>
      }
    >
      <div class="flex flex-col gap-4">
        <Show when={props.connection.problem}>
          {(problem) => (
            <Alert tone={STATE_TONES[state()] === "error" ? "error" : "warning"}>
              {t(`searchConsole.problem.${problem()}`, { account: props.account })}
            </Alert>
          )}
        </Show>
        <Show when={error() ?? failure()}>{(text) => <Alert tone="error">{text()}</Alert>}</Show>
        <dl class="grid grid-cols-2 gap-x-4 gap-y-2 text-sm @2xl:grid-cols-3 [&_dt]:text-muted-foreground">
          <div>
            <dt>{t("searchConsole.lastRead")}</dt>
            <dd>
              {props.connection.last_read_at
                ? formatDateTime(props.connection.last_read_at)
                : t("searchConsole.never")}
            </dd>
          </div>
          <div>
            <dt>{t("searchConsole.through")}</dt>
            <dd>
              {props.connection.read_through
                ? formatDate(props.connection.read_through)
                : t("searchConsole.never")}
            </dd>
          </div>
          <div>
            <dt>{t("searchConsole.nextRead")}</dt>
            <dd>{formatDateTime(props.connection.next_read_at)}</dd>
          </div>
        </dl>
      </div>
      <ConfirmDialog
        open={asking()}
        onOpenChange={setAsking}
        title={t("searchConsole.disconnectTitle")}
        description={t("searchConsole.disconnectHint")}
        confirmLabel={t("searchConsole.disconnect")}
        cancelLabel={t("common.cancel")}
        danger
        pending={disconnect.isPending}
        onConfirm={() => disconnect.mutate()}
      />
    </Card>
  );
}

function PageCard(props: { page: Page; at: number }) {
  const headingId = () => `searched-page-${props.at}`;
  const name = () => props.page.record?.name ?? readable(props.page.address);
  const [proposal, setProposal] = createSignal<string>();
  const [error, setError] = createSignal<string>();
  let place: HTMLElement | undefined;
  const propose = createMutation(() => ({
    mutationFn: (record: Schemas["SearchConsoleRecord"]) =>
      unwrap(
        api.POST("/admin/v1/ai/proposals", {
          ...params(),
          body: {
            kind: "seo",
            entity_type: record.entity_type,
            entity_id: record.id,
            locale: record.locale,
            search_page: props.page.address,
          },
        }),
      ),
    onMutate: () => setError(undefined),
    onSuccess: (p) => {
      setProposal(p.id);
      place?.focus();
    },
    onError: (err) => setError(errorMessage(err)),
  }));
  return (
    <Card
      labelledBy={headingId()}
      title={
        <Show when={recordHref(props.page)} fallback={<span class="wrap-anywhere">{name()}</span>}>
          {(href) => (
            <A href={href()} class="hover:text-accent-700 hover:underline">
              {name()}
            </A>
          )}
        </Show>
      }
      description={
        <Show when={props.page.record}>
          {(r) =>
            [
              t(`searchConsole.kind_${r().entity_type as "product" | "category" | "page"}`),
              r().market_name,
              languageName(r().locale),
            ].join(" · ")
          }
        </Show>
      }
    >
      <div class="flex flex-col gap-4">
        <a
          href={props.page.address}
          target="_blank"
          rel="noopener noreferrer"
          class={`${linkClass} w-fit text-sm wrap-anywhere`}
        >
          {readable(props.page.address)}
          <span class="sr-only"> ({t("searchConsole.newWindow")})</span>
        </a>
        <table class={tableClass} aria-label={t("searchConsole.searches", { name: name() })}>
          <thead>
            <tr>
              <Th>{t("searchConsole.search")}</Th>
              <Th class="text-right">{t("searchConsole.shown")}</Th>
              <Th class="hidden text-right @2xl:table-cell">{t("searchConsole.clicks")}</Th>
              <Th class="text-right">{t("searchConsole.position")}</Th>
            </tr>
          </thead>
          <tbody>
            <For each={props.page.searches}>
              {(s) => (
                <tr>
                  <td class={tdClass}>
                    <span
                      class="wrap-anywhere"
                      classList={{ "font-semibold text-heading": s.just_below }}
                    >
                      {s.query}
                    </span>
                  </td>
                  <td class={`${tdClass} figures text-right`}>
                    {formatNumber(s.impressions, locale())}
                  </td>
                  <td class={`${tdClass} figures hidden text-right @2xl:table-cell`}>
                    {formatNumber(s.clicks, locale())}
                  </td>
                  <td class={`${tdClass} figures text-right`}>
                    {new Intl.NumberFormat(locale(), {
                      minimumFractionDigits: 1,
                      maximumFractionDigits: 1,
                    }).format(s.position)}
                    <Show when={s.just_below}>
                      <span class="block text-xs text-muted-foreground">
                        {t("searchConsole.justBelow")}
                      </span>
                    </Show>
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
        <Show when={error()}>
          <Alert tone="error">{error()}</Alert>
        </Show>
        <Show
          when={props.page.record}
          fallback={<p class="text-sm text-muted-foreground">{t("searchConsole.noRecord")}</p>}
        >
          {(record) => (
            <>
              <Show when={!proposal()}>
                <div>
                  <Button
                    icon="flow-ai"
                    loading={propose.isPending}
                    aria-label={t("searchConsole.proposeFor", { name: name() })}
                    onClick={() => propose.mutate(record())}
                  >
                    {t("searchConsole.propose")}
                  </Button>
                </div>
              </Show>
              <section
                ref={place}
                tabindex="-1"
                class="outline-none empty:hidden"
                aria-label={t("searchConsole.proposal", { name: name() })}
              >
                <Show when={proposal()} keyed>
                  {(id) => (
                    <ProposalCard id={id} awaited onAgain={() => propose.mutate(record())} />
                  )}
                </Show>
              </section>
            </>
          )}
        </Show>
      </div>
    </Card>
  );
}

function ReportView(props: { report: Report; connection: Connection }) {
  return (
    <Switch>
      <Match when={!props.connection.last_read_at && !props.connection.problem}>
        <Card>
          <p class="flex items-center gap-2 text-sm text-muted-foreground" role="status">
            <Spinner size="sm" />
            {t("searchConsole.reading")}
          </p>
        </Card>
      </Match>
      <Match when={!props.report.enough}>
        <Card>
          <EmptyState
            icon="search"
            title={t("searchConsole.early")}
            description={plural("searchConsole.earlyHint", props.report.days)}
          />
        </Card>
      </Match>
      <Match when={props.report.pages.length === 0}>
        <Card>
          <EmptyState
            icon="search"
            title={t("searchConsole.none")}
            description={t("searchConsole.noneHint")}
          />
        </Card>
      </Match>
      <Match when={props.report.pages.length > 0}>
        <section aria-labelledby="searched-pages" class="flex flex-col gap-4">
          <div>
            <h2 id="searched-pages" class="text-base font-semibold text-heading">
              {plural("searchConsole.pages", props.report.pages.length)}
            </h2>
            <p class="text-sm text-muted-foreground">
              {t("searchConsole.period", {
                from: props.report.from ? formatDate(props.report.from) : "",
                to: props.report.through ? formatDate(props.report.through) : "",
              })}
              . {t("searchConsole.rareNote")}
            </p>
          </div>
          <For each={props.report.pages}>{(page, at) => <PageCard page={page} at={at()} />}</For>
        </section>
      </Match>
    </Switch>
  );
}

export default function GoogleSearches() {
  const { can } = useMembership();
  const query = createQuery(() => ({
    queryKey: tenantKey("search-console"),
    reconcile: "address",
    queryFn: () => unwrap(api.GET("/admin/v1/search-console", params())),
    refetchInterval: (q: { state: { data?: State } }) => {
      const c = q.state.data?.connection;
      return c && stateOf(c) === "waiting" ? FIRST_READ_POLL_MS : false;
    },
  }));
  const off = () => query.error instanceof ApiError && query.error.status === 404;
  return (
    <Show when={!off()} fallback={<NotFound />}>
      <PageHeader title={t("searchConsole.title")} description={t("searchConsole.description")} />
      <p role="status" class="sr-only">
        {panelOpen() ? "" : announcement()}
      </p>
      <QueryState query={query}>
        {() => (
          <Show
            when={query.data?.connection}
            fallback={
              <Show
                when={can("admin")}
                fallback={
                  <Card>
                    <EmptyState
                      icon="search"
                      title={t("searchConsole.askAdmin")}
                      description={t("searchConsole.askAdminHint")}
                    />
                  </Card>
                }
              >
                <Show when={query.data}>{(state) => <ConnectCard state={state()} />}</Show>
              </Show>
            }
          >
            {(connection) => (
              <div class="flex flex-col gap-6">
                <ConnectionCard
                  connection={connection()}
                  account={query.data?.account ?? ""}
                  admin={can("admin")}
                />
                <Show when={query.data?.report}>
                  {(report) => <ReportView report={report()} connection={connection()} />}
                </Show>
              </div>
            )}
          </Show>
        )}
      </QueryState>
    </Show>
  );
}
