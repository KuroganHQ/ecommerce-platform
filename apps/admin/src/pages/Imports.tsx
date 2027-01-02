import {
  Alert,
  Badge,
  Button,
  buttonClass,
  Card,
  Checkbox,
  Collapse,
  ConfirmDialog,
  EmptyState,
  FileInput,
  FormGroup,
  labelClass,
  linkClass,
  PermissionDenied,
  ProgressBar,
  Radio,
  SelectField,
  TextField,
  type Tone,
} from "@platform/ui";
import { A, useLocation, useNavigate, useParams } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, createUniqueId, For, onCleanup, Show } from "solid-js";
import { Fact, ImportReport } from "../components/ImportReport.tsx";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { rowTitleClass } from "../components/Row.tsx";
import { StoreFindings } from "../components/StoreFindings.tsx";
import { errorMessage, formatDateTime, plural, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { contentError } from "../lib/content-api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { useMarkets } from "../lib/queries.ts";
import {
  type FeedSource,
  feedPrefill,
  productCounts,
  shopUrl,
  waitingImport,
} from "../lib/store-import.ts";
import { putFile } from "../lib/upload.ts";

const FEED_SOURCES: Record<FeedSource, string> = {
  heureka: "Heureka",
  google: "Google Merchant",
};
const MORE_PROGRESS = [
  "images_downloaded",
  "images_failed",
  "redirects_created",
  "redirects_skipped",
] as const;
const sourceLabel = (s: Schemas["Source"]): string =>
  s === "store" ? t("content.storeSource") : FEED_SOURCES[s];
const SOURCES: readonly Schemas["Source"][] = ["store", "heureka", "google"];
const defaultMarketId = (items: Schemas["Market"][] | undefined): string =>
  items?.find((m) => m.is_default)?.id || items?.[0]?.id || "";
const runTone = (status: string): Tone =>
  status === "applied" ? "success" : status === "failed" ? "error" : "info";
function RunDetail() {
  const qc = useQueryClient();
  const params = useParams();
  const [confirm, setConfirm] = createSignal(false),
    [error, setError] = createSignal<string>();
  const query = createQuery(() => ({
    queryKey: tenantKey("import", params.id),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/imports/{id}", {
          params: { header: tenantHeader(), path: { id: params.id ?? "" } },
        }),
      ),
    refetchInterval: (q) => {
      const s = q.state.data?.status;
      return s === "analyzing" || s === "applying" ? 2000 : false;
    },
  }));
  createEffect(() => {
    const status = query.data?.status;
    if (status) void qc.invalidateQueries({ queryKey: tenantKey("imports") });
  });
  const action = createMutation(() => ({
    mutationFn: (kind: "analyze" | "apply") =>
      unwrap(
        api.POST(
          kind === "apply" ? "/admin/v1/imports/{id}/apply" : "/admin/v1/imports/{id}/analyze",
          { params: { header: tenantHeader(), path: { id: params.id ?? "" } } },
        ),
      ),
    onSuccess: () => {
      setConfirm(false);
      setError(undefined);
      void query.refetch();
    },
    onError: (e: unknown) => {
      setConfirm(false);
      setError(contentError(e));
    },
  }));
  const next = () => {
    const run = query.data;
    if (run?.status !== "analyzed" && run?.status !== "failed") return undefined;
    return (
      <>
        <Button loading={action.isPending} onClick={() => action.mutate("analyze")}>
          {t("content.rerun")}
        </Button>
        <Show when={run.status === "analyzed"}>
          <Button variant="confirm" disabled={action.isPending} onClick={() => setConfirm(true)}>
            {t("content.apply")}
          </Button>
        </Show>
      </>
    );
  };
  return (
    <>
      <PageHeader
        title={
          query.data
            ? t("content.importFrom", { source: sourceLabel(query.data.source) })
            : t("nav.shopImport")
        }
        back={{ href: "/imports", label: t("nav.shopImport") }}
        actions={next()}
      />
      <Show when={error()}>
        <Alert tone="error" class="mb-4">
          {error()}
        </Alert>
      </Show>
      <QueryState query={query}>
        {(run) => (
          <div class="flex max-w-4xl flex-col gap-4">
            <div role="status" class="flex flex-wrap items-center gap-2">
              <Badge tone={runTone(run.status)}>{t(`content.${run.status}`)}</Badge>
              <span class="figures text-sm text-muted-foreground">
                {formatDateTime(run.created_at)}
              </span>
            </div>
            <Show when={run.status === "analyzed"}>
              <p class="text-sm">{t("content.nothingYet")}</p>
            </Show>
            <Show when={run.error}>
              <Alert tone="error">{run.error}</Alert>
            </Show>
            <Show when={run.status === "applying"}>
              <div role="status">
                <ProgressBar
                  showLabel
                  tone="info"
                  label={`${t("content.progress")}: ${run.progress.done}/${run.progress.total}`}
                  max={Math.max(1, run.progress.total)}
                  value={run.progress.done}
                />
              </div>
            </Show>
            <Show
              when={run.status === "applied" || (run.status === "failed" && run.progress.total > 0)}
            >
              <Card aria-label={t("content.finalCounts")} title={t("content.finalCounts")}>
                <dl class="grid grid-cols-2 gap-4 @2xl:grid-cols-4">
                  <Fact label={t("content.products")} value={run.progress.total} />
                  <Fact label={t("content.new_products")} value={run.progress.created} />
                  <Fact label={t("content.updated_products")} value={run.progress.updated} />
                  <Show when={run.progress.over_plan}>
                    {(n) => <Fact label={t("content.over_plan")} value={n()} />}
                  </Show>
                  <Show when={run.progress.failed}>
                    {(count) => <Fact label={t("content.notImported")} value={count()} />}
                  </Show>
                  <Show when={run.progress.total - run.progress.done}>
                    {(count) => <Fact label={t("content.notReached")} value={count()} />}
                  </Show>
                  <For each={MORE_PROGRESS.filter((key) => run.progress[key] > 0)}>
                    {(key) => <Fact label={t(`content.${key}`)} value={run.progress[key]} />}
                  </For>
                </dl>
                <Show when={run.status === "applied"}>
                  <A href="/products" class={`mt-4 inline-block text-sm ${linkClass}`}>
                    {t(
                      run.progress.created > 0 && !run.activate
                        ? "content.seeDrafts"
                        : "content.seeProducts",
                    )}
                  </A>
                </Show>
              </Card>
            </Show>
            <Show when={run.report?.site}>
              {(site) => <StoreFindings site={site()} runId={run.id} />}
            </Show>
            <Show when={run.report}>
              {(report) => (
                <Show when={run.status === "applied"} fallback={<ImportReport report={report()} />}>
                  <Collapse summary={t("content.showReport")}>
                    <ImportReport report={report()} />
                  </Collapse>
                </Show>
              )}
            </Show>
          </div>
        )}
      </QueryState>
      <ConfirmDialog
        open={confirm()}
        onOpenChange={setConfirm}
        title={t("content.apply")}
        description={t(
          query.data?.activate ? "content.applyConfirmActive" : "content.applyConfirm",
        )}
        confirmLabel={t("content.apply")}
        cancelLabel={t("common.cancel")}
        pending={action.isPending}
        onConfirm={() => action.mutate("apply")}
      />
    </>
  );
}
function StoreImportForm() {
  const navigate = useNavigate(),
    qc = useQueryClient(),
    markets = useMarkets();
  const [url, setUrl] = createSignal(""),
    [market, setMarket] = createSignal(""),
    [error, setError] = createSignal<string>();
  const marketId = () => market() || defaultMarketId(markets.data?.items);
  const manyMarkets = () => (markets.data?.items.length ?? 0) > 1;
  const start = createMutation(() => ({
    mutationFn: () => {
      setError(undefined);
      return unwrap(
        api.POST("/admin/v1/imports", {
          params: { header: tenantHeader() },
          body: { source: "store", market_id: marketId(), url: shopUrl(url()) },
        }),
      );
    },
    onSuccess: (created) => {
      void qc.invalidateQueries({ queryKey: tenantKey("imports") });
      navigate(`/imports/${created.run.id}`);
    },
    onError: (e: unknown) => setError(errorMessage(e)),
  }));
  return (
    <form
      class="flex flex-col gap-4"
      onSubmit={(e) => {
        e.preventDefault();
        start.mutate();
      }}
    >
      <p class="text-sm text-muted-foreground">{t("content.storeImportHint")}</p>
      <fieldset
        disabled={start.isPending}
        class="grid min-w-0 gap-4"
        classList={{ "sm:grid-cols-2": manyMarkets() }}
      >
        <TextField
          label={t("content.storeUrl")}
          placeholder="https://www.vas-obchod.cz"
          inputMode="url"
          autocomplete="url"
          required
          value={url()}
          onChange={setUrl}
        />
        <Show when={manyMarkets()}>
          <SelectField
            label={t("content.market")}
            value={marketId()}
            onChange={setMarket}
            options={(markets.data?.items ?? []).map((m) => ({ value: m.id, label: m.name }))}
          />
        </Show>
      </fieldset>
      <Show when={error()}>
        <Alert tone="error">{error()}</Alert>
      </Show>
      <div class="border-t border-border pt-4">
        <Button type="submit" variant="confirm" disabled={!marketId()} loading={start.isPending}>
          {t("content.startStoreImport")}
        </Button>
      </div>
    </form>
  );
}
function ImportList() {
  let alive = true;
  onCleanup(() => {
    alive = false;
  });
  const navigate = useNavigate(),
    markets = useMarkets();
  const list = createQuery(() => ({
    queryKey: tenantKey("imports"),
    queryFn: () => unwrap(api.GET("/admin/v1/imports", { params: { header: tenantHeader() } })),
  }));
  const waiting = () => waitingImport(list.data?.items ?? []);
  const prefill = feedPrefill(useLocation().search);
  const [source, setSource] = createSignal<Schemas["Source"]>(prefill?.source ?? "store"),
    [market, setMarket] = createSignal(""),
    [mode, setMode] = createSignal(prefill ? "url" : "file"),
    [file, setFile] = createSignal<File>(),
    [url, setUrl] = createSignal(prefill?.url ?? ""),
    [activate, setActivate] = createSignal(false),
    [progress, setProgress] = createSignal(0),
    [error, setError] = createSignal<string>();
  const feed = () => source() !== "store";
  const marketId = () => market() || defaultMarketId(markets.data?.items);
  const qc = useQueryClient();
  const fileId = createUniqueId();
  const start = createMutation(() => ({
    mutationFn: async () => {
      setError(undefined);
      setProgress(0);
      const key = tenantKey("imports");
      const header = tenantHeader(),
        f = file();
      if (mode() === "file" && (!f?.size || f.size > 100 * 1024 * 1024))
        throw new Error(t("content.fileRequired"));
      const body: Schemas["NewImport"] = {
        source: source(),
        market_id: marketId(),
        activate: activate(),
        ...(mode() === "file" ? { upload_size: f?.size } : { url: url().trim() }),
      };
      const result = await unwrap(api.POST("/admin/v1/imports", { params: { header }, body }));
      if (mode() === "file") {
        if (!result.upload || !f) throw new Error(t("content.fileRequired"));
        await putFile(result.upload.url, result.upload.headers, f, setProgress);
        await unwrap(
          api.POST("/admin/v1/imports/{id}/analyze", {
            params: { header, path: { id: result.run.id } },
          }),
        );
      }
      return { id: result.run.id, key };
    },
    onSuccess: ({ id, key }) => {
      void qc.invalidateQueries({ queryKey: key });
      if (alive) navigate(`/imports/${id}`);
    },
    onError: (e: unknown) => {
      setError(
        e instanceof Error && e.message === t("content.fileRequired") ? e.message : contentError(e),
      );
      void list.refetch();
    },
  }));
  return (
    <>
      <PageHeader title={t("nav.shopImport")} description={t("content.importLead")} />
      <Show when={waiting()}>
        {(run) => (
          <Card class="mb-4 max-w-2xl" title={t("content.waitingImport")}>
            <dl class="grid grid-cols-[max-content_1fr] gap-x-4 gap-y-1 text-sm [&_dt]:text-muted-foreground">
              <dt>{t("content.source")}</dt>
              <dd>{sourceLabel(run().source)}</dd>
              <Show when={run().url}>
                {(address) => (
                  <>
                    <dt>{t("content.address")}</dt>
                    <dd class="wrap-anywhere">{address()}</dd>
                  </>
                )}
              </Show>
              <Show when={markets.data?.items.find((m) => m.id === run().market_id)}>
                {(m) => (
                  <>
                    <dt>{t("content.market")}</dt>
                    <dd>{m().name}</dd>
                  </>
                )}
              </Show>
              <dt>{t("content.checkedOn")}</dt>
              <dd class="figures">{formatDateTime(run().created_at)}</dd>
            </dl>
            <p class="mt-3 text-sm">{t("content.waitingImportText")}</p>
            <A href={`/imports/${run().id}`} class={`mt-4 ${buttonClass({ variant: "confirm" })}`}>
              {plural("content.reviewProducts", productCounts(run())?.found ?? 0)}
            </A>
          </Card>
        )}
      </Show>
      <Card class="mb-4 max-w-2xl" title={t("content.newImport")}>
        <fieldset class="mb-5 flex flex-col gap-3">
          <legend class={`${labelClass} mb-2`}>{t("content.whereFrom")}</legend>
          <For each={SOURCES}>
            {(value) => (
              <Radio
                name="import-source"
                value={value}
                label={sourceLabel(value)}
                description={t(`content.about_${value}`)}
                checked={source() === value}
                disabled={start.isPending}
                onChange={() => setSource(value)}
              />
            )}
          </For>
        </fieldset>
        <Show when={feed()} fallback={<StoreImportForm />}>
          <form
            class="flex flex-col gap-4"
            onSubmit={(e) => {
              e.preventDefault();
              start.mutate();
            }}
          >
            <fieldset disabled={start.isPending} class="flex min-w-0 flex-col gap-4">
              <QueryState query={markets}>
                {(data) => (
                  <Show when={data.items.length > 1}>
                    <SelectField
                      label={t("content.market")}
                      value={marketId()}
                      onChange={setMarket}
                      options={data.items.map((m) => ({ value: m.id, label: m.name }))}
                    />
                  </Show>
                )}
              </QueryState>
              <fieldset class="flex flex-wrap gap-x-6 gap-y-2">
                <legend class={`${labelClass} mb-2`}>{t("content.mode")}</legend>
                <Radio
                  name="import-mode"
                  value="file"
                  label={t("content.fileMode")}
                  checked={mode() === "file"}
                  onChange={() => setMode("file")}
                />
                <Radio
                  name="import-mode"
                  value="url"
                  label={t("content.urlMode")}
                  checked={mode() === "url"}
                  onChange={() => setMode("url")}
                />
              </fieldset>
              <Show
                when={mode() === "file"}
                fallback={
                  <TextField
                    label={t("content.feedUrl")}
                    type="url"
                    required
                    value={url()}
                    onChange={setUrl}
                  />
                }
              >
                <FormGroup label={t("content.file")} for={fileId}>
                  <FileInput
                    id={fileId}
                    chooseLabel={t("common.chooseFile")}
                    emptyLabel={t("common.noFile")}
                    accept=".xml,application/xml,text/xml"
                    required
                    onChange={setFile}
                  />
                </FormGroup>
              </Show>
            </fieldset>
            <Checkbox
              label={t("content.activate")}
              description={t("content.activateHint")}
              checked={activate()}
              onChange={setActivate}
            />
            <Show when={start.isPending}>
              <div role="status">
                <ProgressBar
                  showLabel
                  tone="info"
                  label={t("content.fileMode")}
                  max={1}
                  value={progress()}
                />
              </div>
            </Show>
            <Show when={error()}>
              <Alert tone="error">{error()}</Alert>
            </Show>
            <div class="border-t border-border pt-4">
              <Button
                type="submit"
                variant="confirm"
                disabled={!marketId()}
                loading={start.isPending}
              >
                {t("content.startImport")}
              </Button>
            </div>
          </form>
        </Show>
      </Card>
      <QueryState query={list}>
        {(data) => (
          <Show
            when={data.items.length}
            fallback={
              <EmptyState
                icon="import"
                title={t("content.emptyImports")}
                description={t("content.emptyImportsDesc")}
              />
            }
          >
            <Card title={t("content.history")} count={data.items.length} padding="none">
              <table class={tableClass} aria-label={t("content.history")}>
                <thead>
                  <tr>
                    <Th>{t("content.source")}</Th>
                    <Th class="hidden @2xl:table-cell">{t("content.status")}</Th>
                    <Th class="text-right">{t("nav.products")}</Th>
                  </tr>
                </thead>
                <tbody>
                  <For each={data.items}>
                    {(run) => (
                      <tr class="relative hover:bg-subtle">
                        <td class={tdClass}>
                          <A href={`/imports/${run.id}`} class={rowTitleClass}>
                            {run.status === "analyzed"
                              ? t("content.reviewPreview", { source: sourceLabel(run.source) })
                              : sourceLabel(run.source)}
                          </A>
                          <p class="figures text-xs text-muted-foreground">
                            {formatDateTime(run.created_at)}
                          </p>
                          <div class="mt-1 @2xl:hidden">
                            <Badge tone={runTone(run.status)}>{t(`content.${run.status}`)}</Badge>
                          </div>
                        </td>
                        <td class={`${tdClass} hidden @2xl:table-cell`}>
                          <Badge tone={runTone(run.status)}>{t(`content.${run.status}`)}</Badge>
                        </td>
                        <td class={`${tdClass} figures text-right`}>
                          <Show when={productCounts(run)} fallback="—">
                            {(counts) => (
                              <>
                                {t("content.foundCount", { count: counts().found })}
                                <p class="text-xs text-muted-foreground">
                                  {t("content.newAndUpdated", counts())}
                                  <Show when={counts().rest}>
                                    {(rest) => `, ${t("content.restCount", { count: rest() })}`}
                                  </Show>
                                </p>
                              </>
                            )}
                          </Show>
                        </td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </Card>
          </Show>
        )}
      </QueryState>
    </>
  );
}
export default function Imports() {
  const { me, can } = useMembership(),
    params = useParams();
  return (
    <QueryState query={me}>
      {() => (
        <Show
          when={can("admin")}
          fallback={
            <PermissionDenied
              title={t("common.forbiddenTitle")}
              description={t("common.forbiddenDesc")}
            />
          }
        >
          <Show when={params.id} fallback={<ImportList />}>
            <RunDetail />
          </Show>
        </Show>
      )}
    </QueryState>
  );
}
