import {
  Alert,
  Badge,
  Button,
  Card,
  Collapse,
  ConfirmDialog,
  EmptyState,
  FileInput,
  FormGroup,
  labelClass,
  linkClass,
  PermissionDenied,
  ProgressBar,
  SelectField,
  type Tone,
} from "@platform/ui";
import { A, useNavigate, useParams, useSearchParams } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, createUniqueId, For, Match, onCleanup, Show, Switch } from "solid-js";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import {
  ProductChanges,
  ProductExport,
  ProductNotes,
  ProductProblem,
} from "../components/ProductImport.tsx";
import { rowTitleClass } from "../components/Row.tsx";
import { formatDateTime, plural, t } from "../i18n/index.ts";
import { api, idempotencyKey, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { contentError } from "../lib/content-api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import {
  download,
  fullMapping,
  guessMapping,
  headerRow,
  IMPORT_FIELDS,
  type ImportKind,
  isWooCommerce,
  MAX_IMPORT_BYTES,
  missingRequired,
  sampleCsv,
} from "../lib/portability.ts";
import { useMarkets } from "../lib/queries.ts";
import { putFile } from "../lib/upload.ts";

type Run = Schemas["DataImport"];
type RunStatus = Schemas["DataImportStatus"];

const KINDS: ImportKind[] = ["customers", "orders", "subscribers", "products"];
const tone: Record<RunStatus, Tone> = {
  pending: "neutral",
  analyzing: "info",
  analyzed: "info",
  applying: "info",
  applied: "success",
  failed: "error",
};
const COUNTS = [
  "with_address",
  "lines",
  "linked_to_customer",
  "number_taken",
  "subscribed",
  "pending_not_marketable",
  "already_subscribed",
  "kept_unsubscribed",
  "new_products",
  "price_changes",
  "stock_changes",
  "new_pictures",
  "over_plan",
  "unchanged",
] as const;
type CountKey = (typeof COUNTS)[number];
const isCount = (k: string): k is CountKey => (COUNTS as readonly string[]).includes(k);

function kindLabel(kind: ImportKind): string {
  return t(`data.kind_${kind}`);
}

const FIELDS = [
  "address",
  "city",
  "company",
  "consent_at",
  "consent_ip",
  "consent_source",
  "consent_text_version",
  "country",
  "currency",
  "email",
  "item_name",
  "lines",
  "locale",
  "name",
  "order_number",
  "phone",
  "placed_at",
  "postal_code",
  "quantity",
  "sku",
  "status",
  "street",
  "total",
  "unit_price",
] as const;

function fieldLabel(name: string): string {
  const known = FIELDS.find((field) => field === name);
  return known ? t(`data.field_${known}`) : name;
}

function outcome({ status, report, progress }: Run): string {
  if (!report) return "—";
  const bad = report.invalid_rows;
  const count = progress.done - (progress.outcomes.number_taken ?? 0);
  if (status === "applied")
    return bad
      ? t("data.importedAndSkipped", { count, bad })
      : t("data.importedCount", { count });
  return bad
    ? t("data.toImportAndBad", { count: report.records, bad })
    : t("data.toImportCount", { count: report.records });
}

const badRows = (run: Run) => (run.status === "applied" ? (run.report?.invalid_rows ?? 0) : 0);

const StatusBadge = (props: { run: Run }) => (
  <Badge tone={badRows(props.run) ? "warning" : tone[props.run.status]}>
    {badRows(props.run)
      ? plural("data.importedBadRows", badRows(props.run))
      : t(`data.status_${props.run.status}`)}
  </Badge>
);

function Counts(props: { counts: Record<string, number> }) {
  return (
    <For each={Object.entries(props.counts).filter(([k]) => isCount(k))}>
      {([key, n]) => (
        <div class="flex flex-col gap-1">
          <dt class="text-sm text-muted-foreground">
            {isCount(key) ? t(`data.count_${key}`) : key}
          </dt>
          <dd class="figures text-lg font-semibold text-heading">{n}</dd>
        </div>
      )}
    </For>
  );
}

const Fact = (props: { label: string; value: number; bad?: boolean }) => (
  <div class="flex flex-col gap-1">
    <dt class="text-sm text-muted-foreground">{props.label}</dt>
    <dd
      class="figures text-lg font-semibold text-heading"
      classList={{ "text-error-700": props.bad }}
    >
      {props.value}
    </dd>
  </div>
);

function Report(props: {
  kind: ImportKind;
  report: Schemas["DataImportReport"];
  applied: boolean;
}) {
  const r = () => props.report;
  return (
    <div class="flex flex-col gap-4">
      <Show when={props.kind === "products"}>
        <ProductNotes report={r()} />
      </Show>
      <Show when={props.kind !== "products" || !props.applied}>
        <Card title={t("data.found")}>
          <dl class="grid grid-cols-2 gap-4 @2xl:grid-cols-4">
            <Fact label={t("data.records")} value={r().records} />
            <Fact label={t("data.new")} value={r().new} />
            <Fact label={t("data.existing")} value={r().existing} />
            <Fact label={t("data.invalid")} value={r().invalid_rows} bad={r().invalid_rows > 0} />
            <Counts counts={r().counts} />
          </dl>
        </Card>
      </Show>
      <Show when={r().errors.length}>
        <Card
          padding="none"
          labelledBy="row-errors"
          title={t("data.rowErrors")}
          description={[
            t(props.kind === "orders" ? "data.orderErrorsDesc" : "data.rowErrorsDesc"),
            r().truncated && t("data.truncated"),
          ]
            .filter(Boolean)
            .join(" ")}
        >
          <div
            // biome-ignore lint/a11y/noNoninteractiveTabindex: the scrollable region must be reachable by keyboard
            tabIndex={0}
            class="max-h-96 overflow-y-auto -outline-offset-2"
          >
            <table class={tableClass} aria-labelledby="row-errors">
              <thead>
                <tr>
                  <Th>{t("data.line")}</Th>
                  <Th>{t("data.problem")}</Th>
                </tr>
              </thead>
              <tbody>
                <For each={r().errors}>
                  {(e) => (
                    <tr class="align-top">
                      <td class={`${tdClass} figures`}>{e.rows?.join(", ") || e.line}</td>
                      <td class={`${tdClass} wrap-anywhere`}>
                        <Show
                          when={props.kind === "products"}
                          fallback={
                            <>
                              <Show when={e.field}>
                                {(field) => (
                                  <span class="font-semibold">{fieldLabel(field())}: </span>
                                )}
                              </Show>
                              {e.detail}
                            </>
                          }
                        >
                          <ProductProblem error={e} />
                        </Show>
                      </td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </div>
        </Card>
      </Show>
      <Show when={r().changes?.length}>
        <ProductChanges report={r()} />
      </Show>
      <Show when={r().preview.length}>
        <Card labelledBy="import-preview" title={t("data.preview")}>
          <ul class="grid gap-3 @3xl:grid-cols-2" aria-labelledby="import-preview">
            <For each={r().preview}>
              {(row) => (
                <li class="rounded-md border border-border p-3">
                  <dl class="grid grid-cols-[max-content_1fr] gap-x-4 gap-y-1 text-sm [&_dt]:text-muted-foreground">
                    <For each={Object.entries(row).filter(([, value]) => value)}>
                      {([field, value]) => (
                        <>
                          <dt>{fieldLabel(field)}</dt>
                          <dd class="wrap-anywhere">
                            {field.endsWith("_at") ? formatDateTime(value) : value}
                          </dd>
                        </>
                      )}
                    </For>
                  </dl>
                </li>
              )}
            </For>
          </ul>
        </Card>
      </Show>
    </div>
  );
}

function RunDetail() {
  const params = useParams();
  const qc = useQueryClient();
  const [confirm, setConfirm] = createSignal(false),
    [error, setError] = createSignal<string>();
  const query = createQuery(() => ({
    queryKey: tenantKey("data-import", params.id),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/data-imports/{id}", {
          params: { header: tenantHeader(), path: { id: params.id ?? "" } },
        }),
      ),
    refetchInterval: (q) => {
      const s = q.state.data?.status;
      return s === "analyzing" || s === "applying" ? 2000 : false;
    },
  }));
  const action = createMutation(() => ({
    mutationFn: (kind: "analyze" | "apply") => {
      const opts = { params: { header: tenantHeader(), path: { id: params.id ?? "" } } };
      return unwrap(
        kind === "apply"
          ? api.POST("/admin/v1/data-imports/{id}/apply", opts)
          : api.POST("/admin/v1/data-imports/{id}/analyze", { ...opts, body: {} }),
      );
    },
    onSuccess: () => {
      setConfirm(false);
      setError(undefined);
      void query.refetch();
      void qc.invalidateQueries({ queryKey: tenantKey("data-imports") });
    },
    onError: (e: unknown) => {
      setConfirm(false);
      setError(contentError(e));
    },
  }));
  const next = () => {
    const run = query.data;
    if (!run) return undefined;
    const rerun = () => (
      <Button loading={action.isPending} onClick={() => action.mutate("analyze")}>
        {t("data.rerun")}
      </Button>
    );
    if (run.status === "failed") return rerun();
    if (run.status !== "analyzed") return undefined;
    return (
      <>
        {rerun()}
        <Show when={(run.report?.records ?? 0) > 0}>
          <Button variant="confirm" disabled={action.isPending} onClick={() => setConfirm(true)}>
            {plural(`data.apply_${run.kind}`, run.report?.records ?? 0)}
          </Button>
        </Show>
      </>
    );
  };
  return (
    <>
      <PageHeader
        title={query.data ? t(`data.title_${query.data.kind}`) : t("data.imports")}
        back={{ href: "/data/imports", label: t("data.imports") }}
        actions={next()}
      />
      <Show when={error()}>
        <Alert tone="error" class="mb-4">
          {error()}
        </Alert>
      </Show>
      <QueryState query={query}>
        {(run: Run) => (
          <div class="flex max-w-5xl flex-col gap-4">
            <div role="status" class="flex flex-wrap items-center gap-2">
              <StatusBadge run={run} />
              <span class="figures text-sm text-muted-foreground">
                {formatDateTime(run.created_at)}
              </span>
            </div>
            <Show when={run.status === "analyzed"}>
              <Show
                when={run.kind === "products" && !run.report?.records && !run.report?.invalid_rows}
                fallback={<p class="text-sm">{t("data.nothingYet")}</p>}
              >
                <Alert tone="info">{t("data.products.nothing")}</Alert>
              </Show>
            </Show>
            <Show when={run.error}>
              <Alert tone="error">
                <Switch fallback={run.error}>
                  <Match when={run.error?.includes("has no price list")}>
                    <p>{t("data.products.noPriceList")}</p>
                    <A class={linkClass} href="/price-lists">
                      {t("nav.priceLists")}
                    </A>
                  </Match>
                  <Match when={run.error?.includes("WooCommerce file")}>
                    {t("data.products.unknownLanguage")}
                  </Match>
                </Switch>
              </Alert>
            </Show>
            <Show when={run.kind === "products" && run.status === "applying"}>
              <p class="text-sm">{t("data.products.goesOn")}</p>
            </Show>
            <Show when={run.status === "applying" || run.status === "applied"}>
              <div role="status" class="rounded-lg border border-border p-4">
                <ProgressBar
                  showLabel
                  tone={run.status === "applied" ? "success" : "info"}
                  label={t("data.progress", {
                    done: run.progress.done,
                    total: run.progress.total,
                    created: run.progress.created,
                    updated: run.progress.updated,
                  })}
                  max={Math.max(1, run.progress.total)}
                  value={run.progress.done}
                />
                <Show when={Object.keys(run.progress.outcomes).length}>
                  <dl class="mt-4 grid grid-cols-2 gap-4 sm:grid-cols-4">
                    <Counts counts={run.progress.outcomes} />
                  </dl>
                </Show>
              </div>
            </Show>
            <Show when={run.report}>
              {(report) => (
                <Show
                  when={run.status === "applied" && run.kind !== "products"}
                  fallback={
                    <Report kind={run.kind} report={report()} applied={run.status === "applied"} />
                  }
                >
                  <Collapse open={badRows(run) > 0} summary={t("content.showReport")}>
                    <Report kind={run.kind} report={report()} applied />
                  </Collapse>
                </Show>
              )}
            </Show>
            <ConfirmDialog
              open={confirm()}
              onOpenChange={setConfirm}
              title={plural(`data.confirm_${run.kind}`, run.report?.records ?? 0)}
              description={t("data.applyConfirm")}
              confirmLabel={t("data.apply")}
              cancelLabel={t("common.cancel")}
              pending={action.isPending}
              onConfirm={() => action.mutate("apply")}
            />
          </div>
        )}
      </QueryState>
    </>
  );
}

function NewImport() {
  let alive = true;
  onCleanup(() => {
    alive = false;
  });
  const navigate = useNavigate(),
    markets = useMarkets(),
    qc = useQueryClient();
  const [search] = useSearchParams();
  const [kind, setKind] = createSignal<ImportKind>(
      KINDS.find((k) => k === search.kind) ?? "customers",
    ),
    [market, setMarket] = createSignal(""),
    [file, setFile] = createSignal<File>(),
    [headers, setHeaders] = createSignal<string[]>([]),
    [mapping, setMapping] = createSignal<Record<string, string>>({}),
    [progress, setProgress] = createSignal(0),
    [error, setError] = createSignal<string>();
  const fileId = createUniqueId();
  const marketId = () =>
    market() ||
    markets.data?.items.find((m) => m.is_default)?.id ||
    markets.data?.items[0]?.id ||
    "";
  const pick = async (f: File | undefined) => {
    setFile(f);
    setError(undefined);
    const head = f ? headerRow(await f.slice(0, 64 * 1024).text()) : [];
    setHeaders(head);
    setMapping(guessMapping(kind(), head));
  };
  const changeKind = (k: ImportKind) => {
    setKind(k);
    setMapping(guessMapping(k, headers()));
  };
  const missing = () => (file() ? missingRequired(kind(), mapping()) : []);
  const start = createMutation(() => ({
    mutationFn: async () => {
      const f = file();
      if (!f?.size || f.size > MAX_IMPORT_BYTES) throw new Error(t("data.fileRequired"));
      setProgress(0);
      const header = idempotencyKey();
      const result = await unwrap(
        api.POST("/admin/v1/data-imports", {
          params: { header },
          body: {
            kind: kind(),
            market_id: marketId(),
            upload_size: f.size,
            mapping: fullMapping(kind(), mapping()),
          },
        }),
      );
      await putFile(result.upload.url, result.upload.headers, f, setProgress);
      const tenant = { "X-Tenant-Id": header["X-Tenant-Id"] };
      await unwrap(
        api.POST("/admin/v1/data-imports/{id}/analyze", {
          params: { header: tenant, path: { id: result.import.id } },
          body: {},
        }),
      );
      return result.import.id;
    },
    onSuccess: (id: string) => {
      void qc.invalidateQueries({ queryKey: tenantKey("data-imports") });
      if (alive) navigate(`/data/imports/${id}`);
    },
    onError: (e: unknown) => {
      setError(
        e instanceof Error && e.message === t("data.fileRequired") ? e.message : contentError(e),
      );
    },
  }));
  return (
    <Card class="mb-4 max-w-2xl" title={t("data.newImport")}>
      <form
        class="flex flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          start.mutate();
        }}
      >
        <fieldset disabled={start.isPending} class="flex min-w-0 flex-col gap-4">
          <div class="grid gap-4 sm:grid-cols-2">
            <SelectField
              label={t("data.kind")}
              value={kind()}
              options={KINDS.map((k) => ({ value: k, label: kindLabel(k) }))}
              onChange={(v) => changeKind(KINDS.find((k) => k === v) ?? "customers")}
            />
            <QueryState query={markets}>
              {(data) => (
                <Show
                  when={
                    data.items.length > 1 && (kind() !== "products" || isWooCommerce(headers()))
                  }
                >
                  <SelectField
                    label={
                      kind() === "products"
                        ? t("data.products.woocommerceMarket")
                        : t("data.market")
                    }
                    value={marketId()}
                    onChange={setMarket}
                    options={data.items.map((m) => ({ value: m.id, label: m.name }))}
                  />
                </Show>
              )}
            </QueryState>
          </div>
          <p class="text-sm text-muted-foreground">{t(`data.hint_${kind()}`)}</p>
          <Show when={kind() !== "products"} fallback={<ProductExport />}>
            <Button
              class="self-start"
              icon="download"
              onClick={() =>
                download(sampleCsv(kind()), "text/csv;charset=utf-8", `${kind()}-sample.csv`)
              }
            >
              {t("data.sample")}
            </Button>
          </Show>
          <FormGroup label={t("data.file")} for={fileId}>
            <FileInput
              id={fileId}
              chooseLabel={t("common.chooseFile")}
              emptyLabel={t("common.noFile")}
              accept=".csv,text/csv"
              required
              onChange={(chosen) => void pick(chosen)}
            />
          </FormGroup>
          <Show when={headers().length && IMPORT_FIELDS[kind()].length}>
            <fieldset class="flex flex-col gap-2">
              <legend class={`${labelClass} mb-1`}>{t("data.mapping")}</legend>
              <p class="text-sm text-muted-foreground">{t("data.mappingHint")}</p>
              <div class="grid gap-4 sm:grid-cols-2">
                <For each={IMPORT_FIELDS[kind()]}>
                  {(field) => (
                    <SelectField
                      label={`${fieldLabel(field.name)}${field.required ? " *" : ""}`}
                      value={mapping()[field.name] ?? ""}
                      options={[
                        { value: "", label: t("data.noColumn") },
                        ...headers().map((h) => ({ value: h, label: h })),
                      ]}
                      onChange={(v) => {
                        const next = { ...mapping() };
                        next[field.name] = v;
                        setMapping(next);
                      }}
                    />
                  )}
                </For>
              </div>
            </fieldset>
          </Show>
        </fieldset>
        <Show when={missing().length}>
          <Alert tone="error">
            {t("data.missing", { fields: missing().map(fieldLabel).join(", ") })}
          </Alert>
        </Show>
        <Show when={start.isPending}>
          <div role="status">
            <ProgressBar
              showLabel
              tone="info"
              label={t("data.uploading")}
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
            disabled={!marketId() || missing().length > 0}
            loading={start.isPending}
          >
            {t("data.start")}
          </Button>
        </div>
      </form>
    </Card>
  );
}

function ImportList() {
  const list = createQuery(() => ({
    queryKey: tenantKey("data-imports"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/data-imports", { params: { header: tenantHeader() } })),
  }));
  return (
    <>
      <PageHeader title={t("data.imports")} description={t("data.importsLead")} />
      <NewImport />
      <QueryState query={list}>
        {(data) => (
          <Show
            when={data.items.length}
            fallback={
              <EmptyState icon="upload" title={t("data.empty")} description={t("data.emptyDesc")} />
            }
          >
            <Card title={t("data.history")} count={data.items.length} padding="none">
              <table class={tableClass} aria-label={t("data.history")}>
                <thead>
                  <tr>
                    <Th>{t("data.import")}</Th>
                    <Th class="hidden @2xl:table-cell">{t("data.status")}</Th>
                    <Th class="text-right @max-2xl:pl-0">{t("data.result")}</Th>
                  </tr>
                </thead>
                <tbody>
                  <For each={data.items}>
                    {(run) => (
                      <tr class="relative hover:bg-subtle">
                        <td class={tdClass}>
                          <A href={`/data/imports/${run.id}`} class={rowTitleClass}>
                            {kindLabel(run.kind)}
                          </A>
                          <p class="figures text-xs text-muted-foreground">
                            {formatDateTime(run.created_at)}
                          </p>
                          <div class="mt-1 @2xl:hidden">
                            <StatusBadge run={run} />
                          </div>
                        </td>
                        <td class={`${tdClass} hidden @2xl:table-cell`}>
                          <StatusBadge run={run} />
                        </td>
                        <td class={`${tdClass} figures text-right @max-2xl:pl-0`}>
                          {outcome(run)}
                          <Show when={badRows(run)}>
                            <A
                              href={`/data/imports/${run.id}`}
                              class={`relative z-10 block text-xs ${linkClass}`}
                            >
                              {t("data.seeBadRows")}
                            </A>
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

/** CSV imports of customers, historical orders, newsletter subscribers and products (WP13b). */
export default function DataImports() {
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
