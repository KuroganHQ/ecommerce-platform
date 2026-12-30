import {
  Alert,
  Badge,
  Button,
  Card,
  Collapse,
  Dialog,
  linkClass,
  showToast,
  TextField,
  type Tone,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, createQuery } from "@tanstack/solid-query";
import { createSignal, createUniqueId, For, type JSX, Show } from "solid-js";
import { formatDate, formatDateTime, locale, t } from "../../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import { safeDownloadUrl } from "../../lib/fulfillment.ts";
import { tenantKey, useMembership } from "../../lib/me.ts";
import {
  type CashStep,
  cameTooLate,
  carrierWords,
  companyNumbers,
  eventKey,
  inPerson,
  isErased,
  labelTask,
  paidBy,
  paymentState,
  refundAction,
  refundReason,
  shipmentKey,
  type TimelineEntry,
  timeline,
  transferGap,
  vatReasonKey,
} from "../../lib/orders.ts";
import { download } from "../../lib/portability.ts";
import { useMarkets } from "../../lib/queries.ts";
import { claims } from "../../lib/session.ts";
import { ApiProblem, problemText } from "../CheckoutSettings.tsx";
import { Th, tableClass, tdClass } from "../Page.tsx";
import { CashAction } from "./CashAction.tsx";
import { BeforeAndAfter, ChangedItems } from "./ChangedItems.tsx";
import { ChangeItems } from "./ItemsDialog.tsx";
import {
  adminMoney,
  customerName,
  DownloadButton,
  FulfillmentState,
  LabelDownload,
  labelReady,
  Picture,
  useFulfillmentRefresh,
  viewMoney,
} from "./shared.tsx";

type Data = { data: Schemas["AdminOrder"] };

export const afterDelivery = "@max-xl:order-2";

const figureCell = `${tdClass} figures whitespace-nowrap text-right`;

export function Items(props: Data) {
  const order = () => props.data.order;
  const product = (line: Schemas["OrderLineView"]) =>
    props.data.line_products.find((p) => p.order_line_id === line.id);
  const price = (line: Schemas["OrderLineView"]) => (
    <>
      <span classList={{ "font-semibold text-heading": line.quantity > 1 }}>{line.quantity}</span> ×{" "}
      {viewMoney(line.unit_price)}
    </>
  );
  return (
    <Card
      title={t("orders.lines")}
      count={order().lines.reduce((sum, line) => sum + line.quantity, 0)}
      actions={<ChangeItems data={props.data} />}
      padding="none"
    >
      <table class={tableClass}>
        <thead class="sr-only @xl:not-sr-only @xl:table-header-group">
          <tr>
            <Th class="pl-4">{t("orders.product")}</Th>
            <Th class="hidden text-right @xl:table-cell">{t("orders.unitPrice")}</Th>
            <Th class="pr-4 text-right">{t("orders.total")}</Th>
          </tr>
        </thead>
        <tbody>
          <For each={order().lines}>
            {(line) => (
              <tr>
                <td class={`${tdClass} pl-4`}>
                  <div class="flex items-center gap-3">
                    <Picture image={product(line)?.image} />
                    <div class="min-w-0">
                      <Show
                        when={product(line)?.product_id}
                        fallback={<span class="font-semibold text-heading">{line.name}</span>}
                      >
                        <A
                          class="font-semibold text-heading hover:text-accent-700 hover:underline"
                          href={`/products/${product(line)?.product_id}`}
                        >
                          {line.name}
                        </A>
                      </Show>
                      <p class="wrap-anywhere text-xs text-muted-foreground">
                        {line.options_label ? `${line.options_label} · ` : ""}
                        {line.sku}
                      </p>
                      <p class="figures text-sm @xl:hidden">{price(line)}</p>
                      <Show when={line.discount.amount_minor !== 0}>
                        <p class="figures text-xs text-muted-foreground">
                          {t("orders.discount")}: {viewMoney(line.discount)}
                        </p>
                      </Show>
                    </div>
                  </div>
                </td>
                <td class={`${figureCell} hidden @xl:table-cell`}>{price(line)}</td>
                <td class={`${figureCell} pr-4 font-semibold text-heading`}>
                  {viewMoney(line.total)}
                </td>
              </tr>
            )}
          </For>
        </tbody>
      </table>
      <div class="border-t border-border">
        <Totals order={order()} />
        <Show when={order().vat_decision}>{(decision) => <VatReason decision={decision()} />}</Show>
      </div>
      <Collapse class="border-t border-border px-4 sm:px-5 py-1.5" summary={t("orders.vatRecap")}>
        <VatRecap order={order()} />
      </Collapse>
    </Card>
  );
}

function Totals(props: { order: Schemas["OrderView"] }) {
  const parts = () =>
    (["subtotal", "discount", "shipping_total", "payment_fee", "rounding"] as const).filter(
      (key) =>
        key === "subtotal" || key === "shipping_total" || props.order[key].amount_minor !== 0,
    );
  return (
    <dl class="ml-auto grid w-full max-w-sm grid-cols-[minmax(0,1fr)_auto] gap-x-6 gap-y-1.5 px-4 sm:px-5 py-3 text-sm [&_dd]:text-right [&_dt]:text-muted-foreground">
      <For each={parts()}>
        {(key) => (
          <>
            <dt>
              {t(`orderTotals.${key}`)}
              <Show when={key === "discount" && props.order.coupon_code}>
                {(code) => <> ({code()})</>}
              </Show>
            </dt>
            <dd class="figures">{viewMoney(props.order[key])}</dd>
          </>
        )}
      </For>
      <dt class="text-base font-semibold text-heading!">{t("orderTotals.total")}</dt>
      <dd class="figures text-base font-semibold text-heading">{viewMoney(props.order.total)}</dd>
      <dt>{t("orders.includesVat")}</dt>
      <dd class="figures text-muted-foreground">{viewMoney(props.order.vat_total)}</dd>
    </dl>
  );
}

function VatReason(props: { decision: Schemas["VatDecision"] }) {
  return (
    <Show when={vatReasonKey(props.decision.reason)}>
      {(key) => (
        <p class="ml-auto max-w-sm px-4 sm:px-5 pb-3 text-sm text-muted-foreground">
          {t(key())}
          <Show when={props.decision.vies}>
            {(vies) => <> {t("orders.viesCheck", { date: formatDateTime(vies().checked_at) })}</>}
          </Show>
        </p>
      )}
    </Show>
  );
}

function VatRecap(props: { order: Schemas["OrderView"] }) {
  return (
    <div class="grid gap-2 pb-2">
      <table class={tableClass}>
        <thead>
          <tr>
            <Th>{t("orders.taxRate")}</Th>
            <Th class="text-right">{t("orders.net")}</Th>
            <Th class="text-right">{t("orders.vat")}</Th>
            <Th class="hidden text-right @xl:table-cell">{t("orders.gross")}</Th>
          </tr>
        </thead>
        <tbody>
          <For each={props.order.vat}>
            {(row) => (
              <tr>
                <td class={tdClass}>{row.rate} %</td>
                <td class={figureCell}>{viewMoney(row.net)}</td>
                <td class={figureCell}>{viewMoney(row.vat)}</td>
                <td class={`${figureCell} hidden @xl:table-cell`}>{viewMoney(row.gross)}</td>
              </tr>
            )}
          </For>
        </tbody>
      </table>
      <For each={props.order.charges.filter((charge) => charge.tax.amount_minor !== 0)}>
        {(charge) => (
          <p class="px-3 text-sm text-muted-foreground">
            {t("orders.chargeVat", {
              charge: t(`chargeKinds.${charge.kind}`),
              total: viewMoney(charge.total),
              vat: viewMoney(charge.tax),
            })}
          </p>
        )}
      </For>
    </div>
  );
}

const rowClass =
  "flex flex-wrap items-start justify-between gap-x-4 gap-y-2 px-4 sm:px-5 py-3 text-sm";

const SENT = {
  deliveredOn: "orders.deliveredOn",
  shippedOn: "orders.shippedOn",
  labelOn: "orders.labelOn",
} as const;
const HANDED_OVER = {
  deliveredOn: "handover.deliveredOn",
  shippedOn: "handover.shippedOn",
  labelOn: "handover.labelOn",
} as const;
const at = (shipment: Schemas["ShipmentView"]) => (inPerson(shipment.carrier) ? HANDED_OVER : SENT);

export function Shipments(props: Data) {
  return (
    <Card
      class={afterDelivery}
      title={t(
        inPerson(props.data.order.shipping.carrier) ? "handover.title" : "fulfillment.shipments",
      )}
      padding="none"
    >
      <ul class="divide-y divide-border">
        <For each={props.data.shipments}>
          {(shipment) => (
            <li class={rowClass}>
              <div class="grid min-w-0 gap-0.5">
                <p class="flex flex-wrap items-center gap-2">
                  <span class="font-semibold text-heading">
                    {t(`carriers.${shipment.carrier}`)}
                  </span>
                  <Show
                    when={shipment.status === "creating" && labelTask(shipment)}
                    fallback={
                      <FulfillmentState
                        value={shipment.status}
                        label={t(shipmentKey(shipment.status, shipment.carrier))}
                      />
                    }
                  >
                    <Badge tone="turn">{t("fulfillment.labelMissing")}</Badge>
                  </Show>
                </p>
                <Show when={shipment.tracking_number}>
                  {(number) => (
                    <p>
                      {t("fulfillment.tracking")}:{" "}
                      <Show
                        when={shipment.tracking_url && safeDownloadUrl(shipment.tracking_url)}
                        fallback={<span class="figures">{number()}</span>}
                      >
                        {(url) => (
                          <a
                            href={url()}
                            target="_blank"
                            rel="noopener noreferrer"
                            class={`figures ${linkClass}`}
                          >
                            {number()}
                          </a>
                        )}
                      </Show>
                    </p>
                  )}
                </Show>
                <Show
                  when={labelTask(shipment)}
                  fallback={
                    <Show when={carrierWords(shipment)}>
                      {(status) => (
                        <p class="text-muted-foreground">
                          {t("fulfillment.carrierStatus")}: {status()}
                        </p>
                      )}
                    </Show>
                  }
                >
                  {(task) => <p>{problemText(task())}</p>}
                </Show>
                <p class="text-muted-foreground">
                  {shipment.delivered_at
                    ? t(at(shipment).deliveredOn, { date: formatDateTime(shipment.delivered_at) })
                    : shipment.shipped_at
                      ? t(at(shipment).shippedOn, { date: formatDateTime(shipment.shipped_at) })
                      : t(at(shipment).labelOn, { date: formatDateTime(shipment.created_at) })}
                </p>
              </div>
              <Show when={labelReady(shipment)}>
                <LabelDownload size="small" orderId={props.data.order.id} />
              </Show>
            </li>
          )}
        </For>
      </ul>
    </Card>
  );
}

const reasonText = (reason: NonNullable<ReturnType<typeof refundReason>>) =>
  "key" in reason ? t(reason.key) : reason.text;

export function Refunds(props: Data) {
  const note = (id: string) => props.data.invoices.find((i) => i.id === id)?.number;
  const changePaid = () => props.data.attempts.some((a) => a.edit_id && a.status === "succeeded");
  return (
    <Card id="refunds" class={afterDelivery} title={t("fulfillment.refunds")} padding="none">
      <ul class="divide-y divide-border">
        <For each={props.data.refunds}>
          {(refund) => (
            <li class={rowClass}>
              <div class="grid min-w-0 gap-0.5">
                <p class="flex flex-wrap items-center gap-2">
                  <span class="figures font-semibold text-heading">{viewMoney(refund.amount)}</span>
                  <FulfillmentState value={refund.status} />
                </p>
                <Show when={refund.owed}>
                  <p>
                    {t("orderItems.owed")}{" "}
                    <Show when={changePaid()}>{t("orderItems.othersWait")}</Show>
                  </p>
                </Show>
                <Show when={refundReason(refund)}>
                  {(reason) => <p class="break-words">{reasonText(reason())}</p>}
                </Show>
                <p class="text-muted-foreground">
                  {formatDateTime(refund.created_at)}
                  <Show when={refund.credit_note_id && note(refund.credit_note_id)}>
                    {(number) => (
                      <>
                        {" · "}
                        {t("fulfillment.creditNote")} {number()}
                      </>
                    )}
                  </Show>
                </p>
                <Show when={refund.iban}>
                  <p class="figures break-words text-muted-foreground">
                    {t("orders.refundTo", { iban: refund.iban ?? "" })}
                  </p>
                </Show>
              </div>
              <Show when={refundAction(refund)}>
                {(action) => <RefundAgain id={refund.id} action={action()} />}
              </Show>
            </li>
          )}
        </For>
      </ul>
    </Card>
  );
}

function RefundAgain(props: { id: string; action: "check" | "retry" }) {
  const refresh = useFulfillmentRefresh();
  const { can } = useMembership();
  const retry = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.POST("/admin/v1/refunds/{id}/retry", {
          params: {
            header: tenantHeader(),
            path: { id: props.id },
            query: { check: props.action === "check" },
          },
        }),
      ),
    onSuccess: ({ status }) => {
      showToast({
        title: {
          pending: t("orders.onItsWay"),
          succeeded: t("orders.moneyReturned"),
          failed: t("orders.refundFailed"),
        }[status],
        tone: status === "failed" ? "error" : undefined,
        closeLabel: t("common.close"),
      });
      void refresh();
    },
  }));
  return (
    <Show when={can("admin")}>
      <Button size="small" icon="retry" loading={retry.isPending} onClick={() => retry.mutate()}>
        {props.action === "check" ? t("orders.checkRefund") : t("common.retry")}
      </Button>
      <ApiProblem error={retry.error} />
    </Show>
  );
}

function OrderNote(props: { orderId: string }) {
  const [note, setNote] = createSignal("");
  const refresh = useFulfillmentRefresh();
  const save = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.POST("/admin/v1/orders/{id}/notes", {
          params: { header: tenantHeader(), path: { id: props.orderId } },
          body: { note: note().trim() },
        }),
      ),
    onSuccess: () => {
      setNote("");
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
      void refresh();
    },
  }));
  return (
    <form
      class="grid gap-2"
      onSubmit={(event) => {
        event.preventDefault();
        if (note().trim() && !save.isPending) save.mutate();
      }}
    >
      <TextField
        label={t("orders.note")}
        description={t("orders.noteHint")}
        multiline
        maxLength={2000}
        value={note()}
        onChange={setNote}
      />
      <ApiProblem error={save.error} />
      <div>
        <Button type="submit" disabled={!note().trim()} loading={save.isPending}>
          {t("fulfillment.addNote")}
        </Button>
      </div>
    </form>
  );
}

const actors = ["customer", "system", "carrier"] as const;

function useActorName() {
  const { can } = useMembership();
  const staff = createQuery(() => ({
    queryKey: tenantKey("staff"),
    queryFn: () => unwrap(api.GET("/admin/v1/staff", { params: { header: tenantHeader() } })),
    enabled: can("admin"),
  }));
  return (entry: TimelineEntry) => {
    const known = actors.find((actor) => actor === entry.actor);
    if (known) return t(`orders.actors.${known}`);
    if (entry.actorKey) return t("audit.apiKey", { name: entry.actorKey });
    if (entry.actor === claims()?.sub) return t("orders.actors.you");
    if (/^[a-z_:]+$/.test(entry.actor)) return t("orders.actors.system");
    return (
      staff.data?.items.find((member) => member.user_id === entry.actor)?.email ??
      t("orders.actors.staff")
    );
  };
}

const orderMoney = (order: Schemas["OrderView"], minor: number) =>
  adminMoney(minor, order.currency);

export function Timeline(props: Data) {
  const actorName = useActorName();
  const kept = new Map<string, TimelineEntry>();
  const entries = () =>
    timeline(props.data).map((entry) => {
      const key = JSON.stringify(entry);
      const same = kept.get(key) ?? entry;
      kept.set(key, same);
      return same;
    });
  const title = (entry: TimelineEntry) =>
    t(eventKey(entry.key, props.data.order.shipping.carrier), {
      amount: entry.amount === undefined ? "" : orderMoney(props.data.order, entry.amount),
      method: entry.method ? t(paidBy(entry.method, entry.paidWith)) : "",
      number: entry.number ?? "",
    });
  return (
    <Card class={afterDelivery} title={t("orders.events")}>
      <OrderNote orderId={props.data.order.id} />
      <ol class="mt-5 flex flex-col">
        <For each={entries()}>
          {(entry) => (
            <li class="relative border-l-2 border-border pb-4 pl-4 text-sm last:border-transparent last:pb-0">
              <span
                aria-hidden="true"
                class="absolute top-1.5 -left-[5px] size-2 rounded-full"
                classList={{
                  "bg-warning-600": entry.warning,
                  "bg-info-600": entry.key === "note",
                  "bg-border-strong": !entry.warning && entry.key !== "note",
                }}
              />
              <p
                class="font-semibold"
                classList={{ "text-warning-700": entry.warning, "text-heading": !entry.warning }}
              >
                {title(entry)}
              </p>
              <For each={entry.transfers}>
                {(transfer) => (
                  <p class="text-xs text-muted-foreground">
                    <Show when={entry.amount === undefined}>
                      {orderMoney(props.data.order, transfer.amount_minor)} ·{" "}
                    </Show>
                    {t("orders.booked", { date: formatDate(transfer.booked_on) })}
                  </p>
                )}
              </For>
              <Show when={entry.gap}>
                {(gap) => (
                  <p class="text-xs text-muted-foreground">
                    {t(gap().key, { amount: orderMoney(props.data.order, gap().minor) })}
                  </p>
                )}
              </Show>
              <Show when={entry.detail}>
                {(detail) => <Detail entry={entry} text={detail()} />}
              </Show>
              <Show when={entry.change}>
                {(change) => (
                  <>
                    <ChangedItems added={change().added} removed={change().removed} />
                    <p class="figures">
                      {t("orderItems.totals", {
                        before: orderMoney(props.data.order, change().from),
                        after: orderMoney(props.data.order, change().to),
                      })}
                    </p>
                    <BeforeAndAfter before={change().before} after={change().after} />
                  </>
                )}
              </Show>
              <p class="text-xs text-muted-foreground">
                {actorName(entry)} · <time dateTime={entry.at}>{formatDateTime(entry.at)}</time>
              </p>
            </li>
          )}
        </For>
      </ol>
    </Card>
  );
}

function Detail(props: { entry: TimelineEntry; text: string }) {
  const said = () => {
    switch (props.entry.key) {
      case "address_changed":
        return t("orders.addressBefore", { address: props.text });
      case "label_created":
        return `${t("fulfillment.tracking")}: ${props.text}`;
      case "payment_succeeded":
      case "payment_failed":
        return t("orders.reference", { reference: props.text });
      default:
        return undefined;
    }
  };
  return (
    <Show when={said()} fallback={<p class="whitespace-pre-wrap break-words">{props.text}</p>}>
      {(text) => <p class="wrap-anywhere text-xs text-muted-foreground">{text()}</p>}
    </Show>
  );
}

export const countryName = (code: string) =>
  new Intl.DisplayNames(locale(), { type: "region" }).of(code) ?? code;

export function Address(props: { address: Omit<Schemas["OrderAddress"], "phone"> }) {
  return (
    <address class="break-words not-italic">
      <p>{props.address.name}</p>
      <Show when={props.address.company}>
        <p>{props.address.company}</p>
      </Show>
      <p>{props.address.street}</p>
      <p>
        {props.address.postal_code} {props.address.city}
      </p>
      <p>{countryName(props.address.country)}</p>
    </address>
  );
}

function Block(props: { title: string; children: JSX.Element }) {
  return (
    <div>
      <h3 class="font-semibold text-heading">{props.title}</h3>
      {props.children}
    </div>
  );
}

export function Customer(props: Data) {
  const order = () => props.data.order;
  const markets = useMarkets();
  const market = () => markets.data?.items.find((m) => m.id === props.data.market_id)?.name;
  const phone = () =>
    order().phone ?? order().shipping_address?.phone ?? order().billing_address?.phone;
  const name = () =>
    customerName((order().billing_address ?? order().shipping_address)?.name, order().email);
  return (
    <Card class={afterDelivery} title={t("orders.customer")}>
      <div class="grid gap-3 break-words text-sm">
        <div>
          <Show
            when={props.data.customer_id}
            fallback={
              <Show when={isErased(order().email) || name() !== order().email}>
                <p class="font-semibold text-heading">{name()}</p>
              </Show>
            }
          >
            {(id) => (
              <p class="font-semibold">
                <A class={linkClass} href={`/customers/${id()}`}>
                  {name()}
                </A>
              </p>
            )}
          </Show>
          <Show when={!isErased(order().email)}>
            <p>
              <a class={linkClass} href={`mailto:${order().email}`}>
                {order().email}
              </a>
            </p>
          </Show>
          <Show when={phone()}>
            {(number) => (
              <p>
                <a class={linkClass} href={`tel:${number().replace(/\s/g, "")}`}>
                  {number()}
                </a>
              </p>
            )}
          </Show>
          <Show when={!props.data.customer_id}>
            <p class="text-muted-foreground">{t("orders.guest")}</p>
          </Show>
        </div>
        <Show when={order().company}>
          {(company) => (
            <Block title={t("orders.company")}>
              <p>{company().name}</p>
              <dl class="grid grid-cols-2 gap-x-4 [&_dt]:text-muted-foreground">
                <For each={companyNumbers(company())}>
                  {(number) => (
                    <>
                      <dt>{t(number.key)}</dt>
                      <dd class="figures">{number.value}</dd>
                    </>
                  )}
                </For>
              </dl>
            </Block>
          )}
        </Show>
        <Show when={!isErased(order().email) && order().billing_address}>
          {(address) => (
            <Block title={t("orders.billingAddress")}>
              <Show
                when={order().shipping_address}
                fallback={<p class="text-muted-foreground">{t("orders.sameAddress")}</p>}
              >
                <Address address={address()} />
              </Show>
            </Block>
          )}
        </Show>
        <Show when={market()}>
          {(name) => (
            <p class="text-muted-foreground">
              {t("checkout.market")}: {name()}
            </p>
          )}
        </Show>
      </div>
    </Card>
  );
}

export function Delivery(props: Data) {
  const shipping = () => props.data.order.shipping;
  const carrier = () => t(`carriers.${shipping().carrier}`);
  const address = () =>
    isErased(props.data.order.email)
      ? undefined
      : (props.data.order.shipping_address ?? props.data.order.billing_address);
  return (
    <Card
      class="@max-xl:order-1"
      title={t("orders.delivery")}
      actions={<EditShippingAddress data={props.data} />}
    >
      <div class="grid gap-3 text-sm">
        <div>
          <p class="font-semibold text-heading">{shipping().name}</p>
          <Show when={carrier() !== shipping().name}>
            <p class="text-muted-foreground">{carrier()}</p>
          </Show>
        </div>
        <Show when={shipping().pickup_point}>
          {(point) => (
            <Block title={t("orders.pickupPoint")}>
              <Address address={{ ...point(), postal_code: point().zip }} />
            </Block>
          )}
        </Show>
        <Show when={address()}>
          {(address) => (
            <Block title={t("orders.recipient")}>
              <Address address={address()} />
              <Show when={address().phone ?? props.data.order.phone}>
                {(phone) => <p class="figures">{phone()}</p>}
              </Show>
            </Block>
          )}
        </Show>
      </div>
    </Card>
  );
}

const cashTones: Record<Schemas["CodStatus"], Tone> = {
  pending: "neutral",
  delivered: "turn",
  collected: "info",
  remitted: "success",
};

const cashState = (attempt: Schemas["Attempt"]) =>
  attempt.cod_status === "collected" && attempt.collector === "merchant"
    ? t("codStates.ours")
    : t(`codStates.${attempt.cod_status ?? "pending"}`);

export function Payment(props: Data & { cash?: CashStep }) {
  const payment = () => props.data.order.payment;
  const state = () =>
    paymentState({
      status: props.data.order.status,
      payment_status: payment().status,
      payment_method: payment().method,
    });
  const last = () => props.data.attempts.findLast((a) => !a.edit_id);
  const cash = () => props.data.attempts.findLast((a) => a.method === "cod");
  const transferred = () =>
    props.data.attempts
      .filter((a) => a === last() || (a.edit_id && a.status === "succeeded"))
      .flatMap((due) =>
        props.data.transfers
          .filter((tx) => tx.attempt_id === due.id)
          .map((came) => ({ due, came })),
      );
  const gap = (came: number, due: Schemas["Attempt"]) =>
    cameTooLate(props.data, due) ? undefined : transferGap(came, due.amount_minor);
  return (
    <Card class={afterDelivery} title={t("orders.payment")}>
      <div class="grid gap-2 text-sm">
        <p class="flex flex-wrap items-center justify-between gap-2">
          <span class="font-semibold text-heading">
            {t(paidBy(payment().method, payment().paid_with))}
          </span>
          <Badge tone={state().tone}>{t(`paymentStatuses.${state().key}`)}</Badge>
        </p>
        <dl class="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1 empty:hidden [&_dd]:text-right [&_dd]:break-words [&_dt]:text-muted-foreground">
          <Show when={last()?.variable_symbol}>
            <dt>{t("pay.vs")}</dt>
            <dd class="figures">{last()?.variable_symbol}</dd>
          </Show>
          <For each={transferred()}>
            {({ came, due }) => (
              <>
                <dt>{t("orders.received")}</dt>
                <dd class="figures">{orderMoney(props.data.order, came.amount_minor)}</dd>
                <Show when={gap(came.amount_minor, due)}>
                  {(gap) => (
                    <dd class="figures col-span-2 text-xs text-muted-foreground">
                      {t(gap().key, { amount: orderMoney(props.data.order, gap().minor) })}
                    </dd>
                  )}
                </Show>
              </>
            )}
          </For>
          <Show when={cash()}>
            {(attempt) => (
              <>
                <Show when={attempt().cod_status !== "pending"}>
                  <dt>{t("pay.codState")}</dt>
                  <dd>
                    <Badge tone={cashTones[attempt().cod_status ?? "pending"]}>
                      <span data-testid="cod-state">{cashState(attempt())}</span>
                    </Badge>
                  </dd>
                </Show>
                <Show when={attempt().tender !== "unknown" && attempt().tender}>
                  {(tender) => (
                    <>
                      <dt>{t("pay.tender")}</dt>
                      <dd>{t(`tenders.${tender()}`)}</dd>
                    </>
                  )}
                </Show>
              </>
            )}
          </Show>
        </dl>
        <Show keyed when={props.cash}>
          {(step) => (
            <div>
              <CashAction data={props.data} step={step} />
            </div>
          )}
        </Show>
      </div>
    </Card>
  );
}

function EInvoice(props: { id: string; number: string; missing: Schemas["EInvoice"]["missing"] }) {
  const save = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.GET("/admin/v1/invoices/{id}/e-invoice", {
          params: { header: tenantHeader(), path: { id: props.id } },
          parseAs: "text",
        }),
      ),
    onSuccess: (xml) => download(xml, "application/xml", `${props.number}.xml`),
  }));
  return (
    <div class="grid basis-full gap-2">
      <Show
        when={props.missing.length}
        fallback={
          <>
            <p>{t("fulfillment.eInvoiceSend")}</p>
            <div>
              <Button
                size="small"
                icon="download"
                loading={save.isPending}
                onClick={() => save.mutate()}
              >
                {t("fulfillment.eInvoice")}
              </Button>
            </div>
            <ApiProblem error={save.error} />
          </>
        }
      >
        <Alert tone="warning">
          <p>
            {t("fulfillment.eInvoiceIncomplete", {
              fields: props.missing.map((f) => t(`fulfillment.eInvoiceMissing.${f}`)).join(", "),
            })}
          </p>
          <p>{t("fulfillment.eInvoiceByHand")}</p>
          <Show when={props.missing.some((f) => f.startsWith("supplier_"))}>
            <p>
              {t("fulfillment.eInvoiceOwnNumbers")}{" "}
              <A class={linkClass} href="/settings/tax">
                {t("nav.taxProfile")}
              </A>
              {", "}
              <A class={linkClass} href="/content/legal">
                {t("content.legal")}
              </A>
            </p>
          </Show>
        </Alert>
      </Show>
    </div>
  );
}

export function Documents(props: Data) {
  return (
    <Card class={afterDelivery} title={t("fulfillment.documents")} padding="none">
      <ul class="divide-y divide-border">
        <For each={props.data.invoices}>
          {(invoice) => (
            <li class={rowClass}>
              <div class="grid gap-0.5">
                <p>
                  {invoice.kind === "credit_note"
                    ? t("fulfillment.creditNote")
                    : t("fulfillment.invoice")}{" "}
                  <span class="figures font-semibold text-heading">{invoice.number}</span>
                </p>
                <p class="figures text-muted-foreground">
                  {formatDate(invoice.issued_on)} · {viewMoney(invoice.total)}
                </p>
                <Show when={!invoice.pdf_ready}>
                  <p class="text-xs text-muted-foreground">{t("fulfillment.pdfPending")}</p>
                </Show>
              </div>
              <Show when={invoice.pdf_ready}>
                <DownloadButton
                  size="small"
                  label={t("orders.pdf")}
                  read={(signal) =>
                    unwrap(
                      api.GET("/admin/v1/invoices/{id}/pdf", {
                        params: { header: tenantHeader(), path: { id: invoice.id } },
                        signal,
                      }),
                    )
                  }
                />
              </Show>
              <Show when={invoice.e_invoice}>
                {(eInvoice) => (
                  <EInvoice id={invoice.id} number={invoice.number} missing={eInvoice().missing} />
                )}
              </Show>
            </li>
          )}
        </For>
      </ul>
      <p class="border-t border-border px-4 sm:px-5 py-2 text-xs text-muted-foreground">
        {t("fulfillment.accountantHint")}
      </p>
    </Card>
  );
}

export function EditShippingAddress(props: { data: Schemas["AdminOrder"] }) {
  const [open, setOpen] = createSignal(false);
  const [address, setAddress] = createSignal<Schemas["CheckoutAddress"]>({
    name: "",
    street: "",
    city: "",
    postal_code: "",
    country: props.data.ship_to_country,
  });
  const refresh = useFulfillmentRefresh();
  const save = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.PUT("/admin/v1/orders/{id}/shipping-address", {
          params: { header: tenantHeader(), path: { id: props.data.order.id } },
          body: address(),
        }),
      ),
    onSuccess: () => {
      setOpen(false);
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
      void refresh();
    },
  }));
  const formId = createUniqueId();
  return (
    <Show when={props.data.actions.edit_address}>
      <Button
        size="small"
        category="tertiary"
        iconOnly
        icon="pencil"
        aria-label={t("orders.editAddress")}
        onClick={() => {
          const current = props.data.order.shipping_address;
          setAddress({
            name: current?.name ?? "",
            company: current?.company,
            street: current?.street ?? "",
            city: current?.city ?? "",
            postal_code: current?.postal_code ?? "",
            country: props.data.ship_to_country,
            phone: current?.phone,
          });
          save.reset();
          setOpen(true);
        }}
      />
      <Dialog
        open={open()}
        onOpenChange={(value) => !save.isPending && setOpen(value)}
        title={t("fulfillment.edit_address")}
        footer={
          <>
            <Button disabled={save.isPending} onClick={() => setOpen(false)}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" form={formId} variant="confirm" loading={save.isPending}>
              {t("common.save")}
            </Button>
          </>
        }
      >
        <form
          id={formId}
          class="grid gap-4 sm:grid-cols-2"
          onSubmit={(event) => {
            event.preventDefault();
            if (props.data.actions.edit_address && !save.isPending) save.mutate();
          }}
        >
          <For
            each={["name", "company", "street", "city", "postal_code", "country", "phone"] as const}
          >
            {(key) => (
              <TextField
                label={t(`fulfillment.${key}`)}
                value={address()[key] ?? ""}
                onChange={(value) => setAddress({ ...address(), [key]: value })}
                required={!["company", "phone"].includes(key)}
                readOnly={key === "country"}
                description={key === "country" ? t("fulfillment.countryHint") : undefined}
              />
            )}
          </For>
          <div class="sm:col-span-2 empty:hidden">
            <ApiProblem error={save.error} />
          </div>
        </form>
      </Dialog>
    </Show>
  );
}
