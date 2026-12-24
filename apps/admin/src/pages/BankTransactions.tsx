import {
  Alert,
  Badge,
  Button,
  Card,
  Dialog,
  EmptyState,
  FileInput,
  FormGroup,
  linkClass,
  SearchBox,
  SelectField,
  type Tone,
} from "@platform/ui";
import { A } from "@solidjs/router";
import {
  createInfiniteQuery,
  createMutation,
  createQuery,
  useQueryClient,
} from "@tanstack/solid-query";
import { createSignal, createUniqueId, For, Show } from "solid-js";
import { ApiProblem } from "../components/CheckoutSettings.tsx";
import { adminMoney } from "../components/order/shared.tsx";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { formatDate, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { acceptEffect, transferGap } from "../lib/orders.ts";
import { useSearchText } from "../lib/search-text.ts";

const statuses: Schemas["TxStatus"][] = [
  "matched",
  "unmatched",
  "partial",
  "overpaid",
  "dismissed",
];
const openStatuses: Schemas["TxStatus"][] = ["unmatched", "partial", "overpaid"];
const formats = ["camt053", "fio_csv", "gpc"] as const;
type Format = (typeof formats)[number];

const txTone: Record<Schemas["TxStatus"], Tone> = {
  matched: "success",
  unmatched: "warning",
  partial: "warning",
  overpaid: "warning",
  dismissed: "neutral",
};

/** Imported bank transactions and statement upload (WP11, A25). */
export default function BankTransactions() {
  const [status, setStatus] = createSignal<Schemas["TxStatus"]>();
  const { q, text, setText } = useSearchText();
  const filtered = () => Boolean(status() || q());
  const list = createInfiniteQuery(() => ({
    queryKey: tenantKey("bank-transactions", status() ?? "", q()),
    queryFn: ({ pageParam }) =>
      unwrap(
        api.GET("/admin/v1/bank-transactions", {
          params: {
            header: tenantHeader(),
            query: { status: status(), q: q() || undefined, cursor: pageParam, limit: 50 },
          },
        }),
      ),
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  }));
  const rows = () => list.data?.pages.flatMap((p) => p.items) ?? [];
  const { can } = useMembership();
  const [importing, setImporting] = createSignal(false);
  const [report, setReport] = createSignal<Schemas["StatementImport"]>();
  const importButton = () => (
    <Show when={can("admin")}>
      <Button icon="import" variant="confirm" onClick={() => setImporting(true)}>
        {t("pay.upload")}
      </Button>
    </Show>
  );
  return (
    <>
      <PageHeader
        title={t("pay.bankTitle")}
        description={t("pay.bankDesc")}
        actions={rows().length || filtered() ? importButton() : undefined}
      />
      <Show when={report()}>
        {(r) => (
          <div class="mb-4" data-testid="import-report">
            <Alert
              live
              tone={r().exceptions ? "warning" : "success"}
              dismissLabel={t("common.close")}
              onDismiss={() => setReport(undefined)}
            >
              {t("pay.imported", {
                imported: r().imported,
                duplicates: r().duplicates,
                debits: r().debits,
                matched: r().matched,
                exceptions: r().exceptions,
              })}{" "}
              <Show when={r().exceptions}>
                <A class={linkClass} href="/payments/exceptions">
                  {t("pay.exceptionsTitle")}
                </A>
              </Show>
            </Alert>
          </div>
        )}
      </Show>
      <Show when={importing()}>
        <StatementUpload
          onClose={() => setImporting(false)}
          onImported={(result) => {
            setImporting(false);
            setReport(result);
          }}
        />
      </Show>
      <Show when={rows().length || filtered() || text()}>
        <div class="mb-4 flex flex-wrap items-center gap-2">
          <SearchBox
            class="min-w-60 flex-1"
            label={t("pay.search")}
            placeholder={t("pay.searchHint")}
            clearLabel={t("common.clearSearch")}
            value={text()}
            onChange={setText}
          />
          <SelectField
            class="w-56"
            hideLabel
            label={t("pay.status")}
            value={status() ?? ""}
            options={[
              { value: "", label: t("pay.allStatuses") },
              ...statuses.map((value) => ({ value, label: t(`txStatuses.${value}`) })),
            ]}
            onChange={(v) => setStatus(statuses.find((s) => s === v))}
          />
        </div>
      </Show>
      <QueryState query={list}>
        {() => (
          <Show
            when={rows().length}
            fallback={
              <EmptyState
                icon={filtered() ? "search" : "document"}
                title={filtered() ? t("pay.noMatches") : t("pay.noTransactions")}
                description={filtered() ? undefined : t("pay.noTransactionsDesc")}
                action={filtered() ? undefined : importButton()}
              />
            }
          >
            <Card
              padding="none"
              footer={
                list.hasNextPage ? (
                  <Button
                    loading={list.isFetchingNextPage}
                    onClick={() => void list.fetchNextPage()}
                  >
                    {t("common.loadMore")}
                  </Button>
                ) : undefined
              }
            >
              <TransactionTable rows={rows()} />
            </Card>
          </Show>
        )}
      </QueryState>
    </>
  );
}

function TransactionTable(props: { rows: Schemas["BankTransaction"][] }) {
  return (
    <table class={tableClass}>
      <thead>
        <tr>
          <Th>{t("pay.counterparty")}</Th>
          <Th class="hidden @2xl:table-cell">{t("pay.order")}</Th>
          <Th class="hidden @2xl:table-cell">{t("pay.status")}</Th>
          <Th class="text-right">{t("pay.amount")}</Th>
        </tr>
      </thead>
      <tbody>
        <For each={props.rows}>
          {(tx) => {
            const order = () => (
              <Show when={tx.order_id}>
                <A class={linkClass} href={`/orders/${tx.order_id}`}>
                  {tx.order_number}
                </A>
              </Show>
            );
            return (
              <tr data-testid="bank-tx">
                <td class={tdClass}>
                  <p class="wrap-anywhere font-semibold text-heading">
                    {tx.counterparty_name ?? t("pay.unknownSender")}
                  </p>
                  <p class="text-xs text-muted-foreground">
                    {t("pay.bookedOn", {
                      date: formatDate(tx.booked_on),
                      source: tx.source === "fio_api" ? t("pay.fromFio") : t("pay.fromStatement"),
                    })}
                  </p>
                  <div class="text-xs">
                    <TxOrigin tx={tx} />
                  </div>
                  <div class="mt-1 grid gap-1 @2xl:hidden">
                    <div class="figures">{order()}</div>
                    <State tx={tx} />
                  </div>
                </td>
                <td class={`${tdClass} figures hidden @2xl:table-cell`}>{order()}</td>
                <td class={`${tdClass} hidden @2xl:table-cell`}>
                  <State tx={tx} />
                </td>
                <td class={`${tdClass} figures whitespace-nowrap text-right`}>
                  <span class="font-semibold text-heading">
                    {adminMoney(tx.amount_minor, tx.currency)}
                  </span>
                  <Show when={tx.expected_minor != null && tx.expected_minor !== tx.amount_minor}>
                    <p class="whitespace-normal text-xs text-muted-foreground">
                      {t("pay.expected", {
                        amount: orderSide(tx, tx.expected_minor ?? 0),
                      })}
                    </p>
                  </Show>
                  <Show when={tx.received_minor > 0}>
                    <p class="whitespace-normal text-xs text-muted-foreground">
                      {t("pay.otherTransfers", {
                        amount: orderSide(tx, tx.received_minor),
                      })}
                    </p>
                  </Show>
                </td>
              </tr>
            );
          }}
        </For>
      </tbody>
    </table>
  );
}

export const orderSide = (tx: Schemas["BankTransaction"], minor: number) =>
  adminMoney(minor, tx.order_currency ?? tx.currency);

export function TxOrigin(props: { tx: Schemas["BankTransaction"] }) {
  return (
    <p class="wrap-anywhere text-muted-foreground empty:hidden">
      {[
        props.tx.counterparty && t("pay.from", { account: props.tx.counterparty }),
        props.tx.variable_symbol && `${t("pay.vs")} ${props.tx.variable_symbol}`,
      ]
        .filter(Boolean)
        .join(" · ")}
    </p>
  );
}

function State(props: { tx: Schemas["BankTransaction"] }) {
  const difference = () => {
    const { tx } = props;
    if (tx.status === "matched") {
      const gap =
        tx.order_status !== "cancelled" &&
        transferGap(tx.received_minor + tx.amount_minor, tx.expected_minor ?? 0);
      return gap ? t(gap.key, { amount: adminMoney(gap.minor, tx.currency) }) : undefined;
    }
    if (tx.status !== "partial" && tx.status !== "overpaid") return undefined;
    const { key, minor } = acceptEffect(tx);
    return key === "short" || key === "over"
      ? t(`pay.${key}`, { amount: adminMoney(minor, tx.currency) })
      : undefined;
  };
  const byHand = () => props.tx.reason === "manual";
  const reason = () => {
    if (byHand() && (props.tx.to_return || props.tx.status !== "matched")) return undefined;
    return props.tx.reason && t(`txReasons.${props.tx.reason}`);
  };
  return (
    <div>
      <Show
        when={props.tx.to_return && props.tx.order_id}
        fallback={
          <Badge tone={txTone[props.tx.status]}>{t(`txStatuses.${props.tx.status}`)}</Badge>
        }
      >
        {(order) => (
          <>
            <Badge tone="warning">{t("pay.refundNeeded")}</Badge>
            <p class="mt-1 text-xs text-muted-foreground">
              {t(byHand() ? "pay.matchedByHand" : "pay.matchedTo", {
                order: props.tx.order_number ?? "",
              })}
            </p>
            <A class={`text-sm ${linkClass}`} href={`/payments/exceptions#order-${order()}`}>
              {t("pay.solve")}
            </A>
          </>
        )}
      </Show>
      <Show when={difference() ?? reason()}>
        {(said) => <p class="mt-1 text-xs text-muted-foreground">{said()}</p>}
      </Show>
      <Show when={props.tx.note}>
        <p class="mt-1 wrap-anywhere text-xs">{props.tx.note}</p>
      </Show>
      <Show when={openStatuses.includes(props.tx.status)}>
        <A class={`text-sm ${linkClass}`} href={`/payments/exceptions#tx-${props.tx.id}`}>
          {t("pay.review")}
        </A>
      </Show>
    </div>
  );
}

/** Upload of a statement file into a market's receiving account. */
function StatementUpload(props: {
  onClose: () => void;
  onImported: (report: Schemas["StatementImport"]) => void;
}) {
  const qc = useQueryClient();
  const accounts = createQuery(() => ({
    queryKey: tenantKey("bank-accounts"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/bank-accounts", { params: { header: tenantHeader() } })),
  }));
  const available = () => accounts.data?.items ?? [];
  const [account, setAccount] = createSignal("");
  const [format, setFormat] = createSignal<Format>("camt053");
  const [file, setFile] = createSignal<File>();
  const fileId = createUniqueId();
  const formId = createUniqueId();
  const upload = createMutation(() => ({
    mutationFn: async () => {
      const f = file();
      const id = account() || available()[0]?.id;
      if (!f || !id) throw new ApiError(400, "invalid_statement");
      return unwrap(
        api.POST("/admin/v1/bank-accounts/{id}/statements", {
          params: { header: tenantHeader(), path: { id }, query: { format: format() } },
          body: [],
          // The raw file is the body (the schema's byte array).
          bodySerializer: () => f,
          headers: { "Content-Type": "application/octet-stream" },
        }),
      );
    },
    onSuccess: (r) => {
      props.onImported(r);
      void qc.invalidateQueries({ queryKey: tenantKey("bank-transactions") });
      void qc.invalidateQueries({ queryKey: tenantKey("payment-exceptions") });
    },
  }));
  return (
    <Dialog
      open
      onOpenChange={(open) => !open && !upload.isPending && props.onClose()}
      size="sm"
      title={t("pay.upload")}
      description={t("pay.uploadDesc")}
      footer={
        <>
          <Button disabled={upload.isPending} onClick={props.onClose}>
            {t("common.cancel")}
          </Button>
          <Show when={available().length}>
            <Button
              type="submit"
              form={formId}
              variant="confirm"
              loading={upload.isPending}
              disabled={!file()}
            >
              {t("pay.importButton")}
            </Button>
          </Show>
        </>
      }
    >
      <QueryState query={accounts}>
        {() => (
          <Show
            when={available().length}
            fallback={
              <p class="text-sm">
                {t("pay.noAccount")}{" "}
                <A class={linkClass} href="/settings/payments">
                  {t("payments.title")}
                </A>
              </p>
            }
          >
            <form
              id={formId}
              class="grid gap-4"
              onSubmit={(e) => {
                e.preventDefault();
                if (!upload.isPending) upload.mutate();
              }}
            >
              <FormGroup label={t("pay.file")} for={fileId}>
                <FileInput
                  id={fileId}
                  chooseLabel={t("common.chooseFile")}
                  emptyLabel={t("common.noFile")}
                  required
                  accept=".xml,.csv,.gpc,.abo,.txt,text/xml,application/xml,text/csv,text/plain"
                  onChange={setFile}
                />
              </FormGroup>
              <SelectField
                label={t("pay.format")}
                description={t(`statementHelp.${format()}`)}
                value={format()}
                options={formats.map((f) => ({ value: f, label: t(`statementFormats.${f}`) }))}
                onChange={(v) => setFormat(formats.find((f) => f === v) ?? "camt053")}
              />
              <SelectField
                label={t("pay.account")}
                value={account() || (available()[0]?.id ?? "")}
                options={available().map((a) => ({
                  value: a.id,
                  label: `${a.iban} (${a.currency})${a.active ? "" : ` · ${t("pay.retired")}`}`,
                }))}
                onChange={setAccount}
              />
              <ApiProblem error={upload.error} />
            </form>
          </Show>
        )}
      </QueryState>
    </Dialog>
  );
}
