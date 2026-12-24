import {
  Badge,
  buttonClass,
  Card,
  EmptyState,
  Icon,
  linkClass,
  Menu,
  type Tone,
} from "@platform/ui";
import { A, useNavigate, useParams } from "@solidjs/router";
import { createQuery } from "@tanstack/solid-query";
import { For, type JSX, Show } from "solid-js";
import { Address } from "../components/order/OrderSections.tsx";
import { ProblemBadge, ReturnBadge, viewMoney } from "../components/order/shared.tsx";
import { PageHeader, QueryState, tableClass, tdClass } from "../components/Page.tsx";
import { rowTitleClass } from "../components/Row.tsx";
import { formatDate, languageName, plural, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { subscriberTone } from "../lib/marketing.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { paymentState, shippingState } from "../lib/orders.ts";
import { Spent } from "./Customers.tsx";

type Customer = Schemas["CustomerDetail"];

const RECENT = 10;

export default function CustomerDetail() {
  const params = useParams();
  const id = () => params.id ?? "";
  const customer = createQuery(() => ({
    queryKey: tenantKey("customer", id()),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/customers/{id}", {
          params: { header: tenantHeader(), path: { id: id() } },
        }),
      ),
  }));
  const orders = createQuery(() => ({
    queryKey: tenantKey("orders", "customer", id()),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/orders", {
          params: { header: tenantHeader(), query: { customer_id: id(), limit: RECENT } },
        }),
      ),
  }));
  return (
    <Show
      when={!customer.isError && customer.data}
      fallback={<QueryState query={customer}>{() => null}</QueryState>}
    >
      {(c) => (
        <>
          <Header customer={c()} />
          <div class="grid items-start gap-4 @4xl:grid-cols-[minmax(0,1fr)_20rem]">
            <div class="flex min-w-0 flex-col gap-4">
              <Facts customer={c()} />
              <Card title={t("customers.orders")} padding="none" footer={allOrders(c())}>
                <QueryState query={orders}>
                  {(page) => (
                    <Show
                      when={page.items.length}
                      fallback={
                        <EmptyState
                          icon="list-task"
                          title={t("customers.noOrder")}
                          description={t("customers.noOrderDesc")}
                        />
                      }
                    >
                      <OrderRows orders={page.items} />
                    </Show>
                  )}
                </QueryState>
              </Card>
            </div>
            <aside class="grid min-w-0 gap-4 @xl:grid-cols-2 @xl:items-start @4xl:grid-cols-1">
              <Contact customer={c()} />
              <Consent customer={c()} />
              <Addresses customer={c()} />
            </aside>
          </div>
        </>
      )}
    </Show>
  );
}

const allOrders = (c: Customer): JSX.Element =>
  c.orders > RECENT ? (
    <A class={`text-sm ${linkClass}`} href={`/orders?customer_id=${c.id}`}>
      {plural("customers.allTheirs", c.orders)}
    </A>
  ) : undefined;

function Header(props: { customer: Customer }) {
  const navigate = useNavigate();
  const { can } = useMembership();
  return (
    <PageHeader
      back={{ href: "/customers", label: t("customers.title") }}
      title={props.customer.name ?? props.customer.email}
      description={
        <>
          {t("customers.since", { date: formatDate(props.customer.created_at) })}
          <span class="mt-1 grid gap-1 @4xl:hidden">
            <Reach customer={props.customer} />
          </span>
        </>
      }
      actions={
        <>
          <a class={buttonClass({})} href={`mailto:${props.customer.email}`}>
            <Icon name="mail" />
            {t("customers.write")}
          </a>
          <Show when={can("admin")}>
            <Menu
              triggerLabel={t("orders.moreActions")}
              triggerClass={buttonClass({ iconOnly: true })}
              trigger={<Icon name="ellipsis_v" />}
              items={[{ label: t("customers.privacy"), onSelect: () => navigate("/data/privacy") }]}
            />
          </Show>
        </>
      }
    />
  );
}

function Facts(props: { customer: Customer }) {
  const fact = (label: string, value: JSX.Element, hint?: string) => (
    <div class="flex min-w-0 flex-col gap-0.5 bg-background px-4 py-3 @max-lg:first:col-span-2">
      <dt class="text-sm text-muted-foreground">{label}</dt>
      <dd class="figures text-xl font-semibold text-heading">
        {value}
        <Show when={hint}>
          <span class="block text-xs font-normal text-muted-foreground">{hint}</span>
        </Show>
      </dd>
    </div>
  );
  return (
    <dl class="grid grid-cols-2 gap-px overflow-hidden rounded-lg border border-border bg-border @lg:grid-cols-3">
      {fact(
        t("customers.spent"),
        <Spent amounts={props.customer.spent} />,
        props.customer.spent.length ? t("customers.spentHint") : undefined,
      )}
      {fact(t("customers.orders"), props.customer.orders)}
      {fact(
        t("customers.lastOrder"),
        props.customer.last_order_at ? formatDate(props.customer.last_order_at) : "—",
      )}
    </dl>
  );
}

function OrderRows(props: { orders: Schemas["AdminOrderSummary"][] }) {
  return (
    <table class={tableClass} aria-label={t("customers.orders")}>
      <thead class="sr-only">
        <tr>
          <th scope="col">{t("orders.order")}</th>
          <th scope="col">{t("orders.status")}</th>
          <th scope="col">{t("orders.total")}</th>
        </tr>
      </thead>
      <tbody>
        <For each={props.orders.toSorted((a, b) => b.placed_at.localeCompare(a.placed_at))}>
          {(order) => {
            const payment = paymentState(order);
            const shipping = shippingState(order);
            const badges = () => (
              <span class="flex flex-wrap gap-1">
                <Badge tone={payment.tone}>{t(`paymentStatuses.${payment.key}`)}</Badge>
                <Badge tone={shipping.tone}>{t(`shippingStates.${shipping.key}`)}</Badge>
                <ReturnBadge order={order} />
                <Show when={order.exception_money}>
                  {(money) => <ProblemBadge money={money()} />}
                </Show>
              </span>
            );
            return (
              <tr class="relative hover:bg-subtle">
                <td class={`${tdClass} pl-4`}>
                  <A class={rowTitleClass} href={`/orders/${order.id}`}>
                    {order.number}
                  </A>
                  <p class="figures whitespace-nowrap text-xs text-muted-foreground">
                    {formatDate(order.placed_at)}
                  </p>
                  <div class="mt-1 @xl:hidden">{badges()}</div>
                </td>
                <td class={`${tdClass} hidden @xl:table-cell`}>{badges()}</td>
                <td class={`${tdClass} figures whitespace-nowrap pr-4 text-right`}>
                  <span class="font-semibold text-heading">{viewMoney(order.total)}</span>
                  <p class="text-xs text-muted-foreground">
                    {plural("orders.pieces", order.item_count)}
                  </p>
                </td>
              </tr>
            );
          }}
        </For>
      </tbody>
    </table>
  );
}

const attributes =
  "grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-2 text-sm [&_dd]:wrap-anywhere [&_dt]:text-muted-foreground";

function Reach(props: { customer: Customer }) {
  return (
    <>
      <a class={`wrap-anywhere ${linkClass}`} href={`mailto:${props.customer.email}`}>
        {props.customer.email}
      </a>
      <Show when={props.customer.phone}>
        {(phone) => (
          <a class={linkClass} href={`tel:${phone().replace(/\s/g, "")}`}>
            {phone()}
          </a>
        )}
      </Show>
    </>
  );
}

function Contact(props: { customer: Customer }) {
  return (
    <Card title={t("customers.contact")}>
      <div class="mb-3 hidden gap-1 text-sm @4xl:grid">
        <Reach customer={props.customer} />
      </div>
      <dl class={attributes}>
        <dt>{t("customers.language")}</dt>
        <dd>{languageName(props.customer.locale)}</dd>
        <dt>{t("customers.account")}</dt>
        <dd>{props.customer.has_password ? t("customers.password") : t("customers.linkOnly")}</dd>
      </dl>
    </Card>
  );
}

function Consent(props: { customer: Customer }) {
  const newsletter = (): { tone: Tone; label: string } => {
    const status = props.customer.newsletter;
    return status
      ? { tone: subscriberTone[status], label: t(`marketing.status_${status}`) }
      : { tone: "neutral", label: t("customers.newsletterNone") };
  };
  const reviews = (): { tone: Tone; label: string } =>
    props.customer.review_invites
      ? { tone: "success", label: t("customers.allowed") }
      : { tone: "neutral", label: t("customers.refused") };
  return (
    <Card title={t("customers.consent")}>
      <dl class={attributes}>
        <dt>{t("customers.newsletter")}</dt>
        <dd>
          <Badge tone={newsletter().tone}>{newsletter().label}</Badge>
        </dd>
        <dt>{t("customers.reviewInvites")}</dt>
        <dd>
          <Badge tone={reviews().tone}>{reviews().label}</Badge>
        </dd>
      </dl>
    </Card>
  );
}

function Addresses(props: { customer: Customer }) {
  return (
    <Show when={props.customer.addresses.length > 0 || props.customer.last_order_address}>
      <Card title={t("customers.addresses")}>
        <div class="grid gap-4 text-sm">
          <For
            each={props.customer.addresses}
            fallback={
              <Show when={props.customer.last_order_address}>
                {(address) => (
                  <div>
                    <Address address={address()} />
                    <p class="mt-1 text-muted-foreground">{t("customers.addressLast")}</p>
                  </div>
                )}
              </Show>
            }
          >
            {(address) => (
              <div>
                <Address address={address} />
                <Show when={address.is_default && props.customer.addresses.length > 1}>
                  <p class="mt-1">
                    <Badge>{t("customers.addressDefault")}</Badge>
                  </p>
                </Show>
              </div>
            )}
          </For>
        </div>
      </Card>
    </Show>
  );
}
