import { Alert, Button, Card, EmptyState, LoadingState, Radio, SelectField } from "@platform/ui";
import { useBeforeLeave } from "@solidjs/router";
import { createQuery, useQueryClient } from "@tanstack/solid-query";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  on,
  onCleanup,
  onMount,
  Show,
} from "solid-js";
import { createStore, unwrap as plain, reconcile } from "solid-js/store";
import { ItemRow } from "../components/order/ItemRow.tsx";
import { CustomerCards } from "../components/order/NewOrderCustomer.tsx";
import { ItemSearch } from "../components/order/OrderSearch.tsx";
import { PickupMap } from "../components/order/PickupMap.tsx";
import { PickupPoints } from "../components/order/PickupPoints.tsx";
import { viewMoney } from "../components/order/shared.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { PlanWay } from "../components/Plan.tsx";
import { errorMessage, languageInText, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, submission, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";
import {
  type Draft,
  emptyDraft,
  fillCustomer,
  knownFromAccount,
  knownFromOrder,
  noCustomer,
  orderInput,
  type Person,
  stillMissing,
  validQuantity,
} from "../lib/new-order.ts";
import { vatReasonKey } from "../lib/orders.ts";
import { useMarkets } from "../lib/queries.ts";

const PAGE = "/orders/new";

type Order = Schemas["ManualOrder"];
type Preview = Schemas["ManualOrderPreview"];

const parts = [
  "cart_unavailable",
  "email",
  "billing_address",
  "shipping_method",
  "pickup_point",
  "phone",
  "payment_method",
] as const;

const noMethod: Partial<Draft> = { method_id: null, needs_point: false, point: null };
const noLongerOffered: Record<string, Partial<Draft>> = {
  unknown_shipping_method: noMethod,
  unknown_payment_method: { payment: null },
  cod_not_allowed: { payment: null },
  cod_not_at_this_point: { payment: null },
  pickup_point_gone: { point: null },
};

const problemText = (error: unknown) =>
  error instanceof ApiError && error.code === "unknown_variant"
    ? t("newOrder.notSold")
    : error instanceof ApiError && error.status === 404
      ? t("newOrder.noDomain")
      : errorMessage(error);

const choiceLabel = (name?: string, price?: Schemas["MoneyView"] | null) =>
  [name, price && viewMoney(price)].filter(Boolean).join(" · ");

const askPreview = (order: Order) =>
  unwrap(api.POST("/admin/v1/orders/preview", { params: { header: tenantHeader() }, body: order }));

const previewOf = (order: Order) => ({
  queryKey: tenantKey("order-preview", order),
  queryFn: () => askPreview(order),
  staleTime: Number.POSITIVE_INFINITY,
});

async function details(person: Person) {
  const header = tenantHeader();
  const orderId =
    person.order_id ??
    (
      await unwrap(
        api.GET("/admin/v1/orders", {
          params: { header, query: { customer_id: person.customer_id, limit: 1 } },
        }),
      )
    ).items[0]?.id;
  if (orderId) {
    const last = await unwrap(
      api.GET("/admin/v1/orders/{id}", { params: { header, path: { id: orderId } } }),
    );
    return { ...knownFromOrder(last), email: person.email };
  }
  return knownFromAccount(
    await unwrap(
      api.GET("/admin/v1/customers/{id}", {
        params: { header, path: { id: person.customer_id ?? "" } },
      }),
    ),
  );
}

export default function NewOrder() {
  const [loaded] = performance.getEntriesByType("navigation");
  if (loaded && new URL(loaded.name).pathname !== PAGE && !history.state?.reloaded) {
    onMount(() => {
      history.replaceState({ ...history.state, reloaded: true }, "", PAGE);
      location.reload();
    });
    return <LoadingState label={t("common.loading")} />;
  }
  useBeforeLeave((e) => {
    if (typeof e.to !== "string") return;
    e.preventDefault();
    location.assign(e.to);
  });
  const markets = useMarkets();
  return (
    <>
      <PageHeader
        title={t("newOrder.title")}
        description={t("newOrder.lead")}
        back={{ href: "/orders", label: t("orders.title") }}
      />
      <QueryState query={markets}>
        {(list) => (
          <Show
            when={list.items.find((m) => m.is_default) ?? list.items[0]}
            fallback={
              <EmptyState
                icon="earth"
                title={t("checkout.noMarkets")}
                description={t("checkout.noMarketsDesc")}
              />
            }
          >
            {(first) => (
              <Show keyed when={JSON.stringify(tenantKey())}>
                {(_shop) => <OrderForm markets={list.items} first={first()} />}
              </Show>
            )}
          </Show>
        )}
      </QueryState>
    </>
  );
}

function OrderForm(props: { markets: Schemas["Market"][]; first: Schemas["Market"] }) {
  const qc = useQueryClient();
  const [draft, setDraft] = createStore(emptyDraft(props.first));
  const input = (): Order => JSON.parse(JSON.stringify(orderInput(draft)));
  const [asked, setAsked] = createSignal(input(), {
    equals: (a, b) => JSON.stringify(a) === JSON.stringify(b),
  });
  const settle = () => setAsked(input());
  const choose = (change: Partial<Draft>) => {
    setDraft(change);
    settle();
  };

  const preview = createQuery(() => previewOf(asked()));
  const [shown, setShown] = createSignal<Preview>();
  const [dropped, setDropped] = createSignal("");
  const [tried, setTried] = createSignal(false);
  const [notice, setNotice] = createSignal<{
    tone: "warning" | "error";
    text: string;
    error?: unknown;
  }>();
  const [creating, setCreating] = createSignal(false);
  const [loading, setLoading] = createSignal<Person>();
  const [mapOpen, setMapOpen] = createSignal(false);
  const sending = submission();
  let askAgain = false;
  let alive = true;
  onCleanup(() => {
    alive = false;
  });
  let alertBox: HTMLDivElement | undefined;
  let pointChoice: HTMLDivElement | undefined;

  createEffect(
    on(
      () => preview.data,
      (fresh) => {
        if (!fresh) return;
        setShown(fresh);
        const { method_id } = draft;
        if (!method_id || fresh.checkout.shipping_methods.some((m) => m.id === method_id)) return;
        setDropped(t("errors.unknown_shipping_method"));
        choose(noMethod);
      },
    ),
  );
  createEffect(on(asked, () => setNotice(undefined), { defer: true }));
  const parcelCountry = () => (draft.elsewhere ? draft.delivery : draft.billing).country;
  createEffect(
    on(
      parcelCountry,
      () => {
        if (!draft.point) return;
        if (draft.needs_point) setDropped(t("newOrder.pointDropped"));
        choose({ point: null });
      },
      { defer: true },
    ),
  );
  const refusal = () => (preview.error instanceof ApiError ? preview.error.code : undefined);
  createEffect(() => {
    const change = noLongerOffered[refusal() ?? ""];
    if (!change) return;
    setDropped(errorMessage(preview.error));
    choose(change);
  });
  const refused = (code: string) => (refusal() === code ? errorMessage(preview.error) : undefined);

  const phoneProblem = () => {
    const view = checkout();
    if (!tried() || !view?.missing.includes("phone")) return undefined;
    if (view.shipping_method_id !== draft.method_id) return undefined;
    if ((view.phone ?? "") !== draft.phone.trim()) return undefined;
    return t(view.phone ? "errors.phone_not_polish" : "errors.phone_required");
  };

  const market = () => props.markets.find((m) => m.id === draft.market_id) ?? props.first;
  const checkout = () => shown()?.checkout;
  const exempt = () => checkout()?.vat_decision.treatment === "intra_eu_exempt";
  const priced = (variantId: string) =>
    checkout()?.cart.lines.find((l) => l.variant_id === variantId);
  const short = (variantId: string) => shown()?.short.find((l) => l.variant_id === variantId);
  const methods = () => (checkout()?.shipping_methods ?? []).filter((m) => m.price != null);
  const pickup = () => methods().find((m) => m.id === draft.method_id && m.needs_pickup_point);
  const pointList = () => (pickup()?.has_point_list ? pickup() : undefined);
  const pointMap = () => (pickup() && !pointList() ? checkout()?.packeta : undefined);
  const paymentHint = (kind: Schemas["MethodKind"]) => {
    if (kind === "fake") return undefined;
    const hint = t(`newOrder.paymentHint.${kind}`);
    if (kind !== "cod") return hint;
    const carrier = pointList()?.carrier;
    if (carrier === "dpd_cz_point") return `${hint} ${t("newOrder.codDpdBox")}`;
    if (carrier === "balikovna_point") return `${hint} ${t("newOrder.codBalikovnaBox")}`;
    return carrier === "inpost_point" ? `${hint} ${t("newOrder.codInpostPoint")}` : hint;
  };
  const payments = () => (checkout()?.payment_methods ?? []).filter((p) => p.selectable);
  const settled = () => !preview.isFetching && JSON.stringify(input()) === JSON.stringify(asked());

  const unsold = createQuery(() => ({
    queryKey: tenantKey("order-unsold", asked().market_id, asked().lines),
    queryFn: async () => {
      const { market_id, lines } = asked();
      const sold = await Promise.all(
        lines.map((line) =>
          askPreview({ market_id, lines: [line] }).then(
            () => true,
            () => false,
          ),
        ),
      );
      return lines.filter((_, i) => !sold[i]).map((line) => line.variant_id);
    },
    enabled: refusal() === "unknown_variant",
  }));
  const notSold = (variantId: string) =>
    refusal() === "unknown_variant" && unsold.data?.includes(variantId);

  const quantityError = (line: Draft["lines"][number]) => {
    if (!validQuantity(line.quantity)) return t("newOrder.quantityInvalid");
    if (notSold(line.variant_id)) return t("newOrder.itemNotSold");
    const gap = short(line.variant_id);
    return gap && t("newOrder.onlyInStock", { count: gap.available });
  };

  const stop = (tone: "warning" | "error", text: string, error?: unknown) => {
    setNotice({ tone, text, error });
    queueMicrotask(() => alertBox?.focus());
  };

  let picks = 0;
  let fillLater: (() => void) | undefined;
  const notFilled = () => {
    const person = loading();
    if (!person) return;
    picks += 1;
    setLoading(undefined);
    settle();
    stop("error", t("newOrder.notFilled", { name: person.name || person.email }));
  };
  const pickCustomer = async (person: Person) => {
    const pick = ++picks;
    setLoading(person);
    setDraft(noCustomer(market()));
    const before = structuredClone(plain(draft));
    setNotice(undefined);
    try {
      const known = await details(person);
      const fill = () => {
        if (!alive || pick !== picks) return;
        setDraft(reconcile(fillCustomer(plain(draft), before, known), { key: "variant_id" }));
        settle();
        setLoading(undefined);
      };
      if (creating()) fillLater = fill;
      else fill();
    } catch {
      if (alive && pick === picks) notFilled();
    }
  };

  const changeMarket = (id: string) => {
    const next = props.markets.find((m) => m.id === id);
    if (!next) return;
    setShown(undefined);
    setDropped("");
    for (const group of ["billing", "delivery"] as const) {
      const { street, city } = draft[group];
      if (!street.trim() && !city.trim()) setDraft(group, "country", next.country_codes[0] ?? "");
    }
    choose({ market_id: id, ...noMethod, payment: null });
    notFilled();
  };

  const pointChosen = (point: Draft["point"]) => {
    setMapOpen(false);
    if (point) {
      setDropped("");
      choose({ point });
    }
    setTimeout(() => pointChoice?.querySelector("button")?.focus());
  };

  const missing = createMemo(() => {
    const view = checkout();
    if (!view) return [];
    const names = stillMissing(view.missing, draft);
    return parts
      .filter((part) => names.includes(part))
      .map((part) => t(`newOrder.missing.${part}`));
  });

  const create = async () => {
    if (creating()) return;
    const seen = checkout()?.totals.total;
    const same = (total: Schemas["MoneyView"]) =>
      total.amount_minor === seen?.amount_minor && total.currency === seen.currency;
    const newTotal = (total: Schemas["MoneyView"]) =>
      t("newOrder.changed", { before: seen ? viewMoney(seen) : "–", now: viewMoney(total) });
    setCreating(true);
    setNotice(undefined);
    setTried(true);
    let done = false;
    let answered = true;
    let posted = false;
    try {
      const order = input();
      setAsked(order);
      const staleTime = askAgain ? 0 : Number.POSITIVE_INFINITY;
      const now = await qc.fetchQuery({ ...previewOf(order), staleTime });
      if (!alive) return;
      setShown(now);
      const { total } = now.checkout.totals;
      if (draft.lines.some(quantityError)) return stop("error", t("newOrder.checkItems"));
      if (missing().length)
        return stop("error", t("newOrder.incomplete", { parts: missing().join(", ") }));
      if (!same(total)) return stop("warning", newTotal(total));
      const body = { order, total_minor: total.amount_minor, currency: total.currency };
      posted = true;
      const answer = await api.POST("/admin/v1/orders", {
        params: { header: sending.header(body) },
        body,
      });
      if (!alive) return;
      const fresh = answer.error && "preview" in answer.error ? answer.error.preview : undefined;
      if (fresh) {
        qc.setQueryData(previewOf(order).queryKey, fresh);
        setShown(fresh);
        if (fresh.short.length) return stop("error", t("newOrder.checkItems"));
        if (!same(fresh.checkout.totals.total))
          return stop("warning", newTotal(fresh.checkout.totals.total));
      }
      const made = await unwrap(Promise.resolve(answer));
      sending.done();
      done = true;
      location.replace(`/orders/${made.order_id}`);
    } catch (e) {
      answered = e instanceof ApiError && e.status < 500;
      if (!alive) return;
      stop("error", posted && !answered ? t("newOrder.unanswered") : problemText(e), e);
      if (answered) void preview.refetch();
    } finally {
      askAgain = answered;
      if (answered) qc.removeQueries({ queryKey: tenantKey("order-preview"), type: "inactive" });
      if (!done) setCreating(false);
      if (posted && !answered) {
        picks += 1;
        setLoading(undefined);
      } else {
        const refusal = posted ? notice() : undefined;
        fillLater?.();
        if (refusal) setNotice(refusal);
      }
      fillLater = undefined;
    }
  };

  return (
    <div class="grid grid-cols-[minmax(0,1fr)] items-start gap-4 @4xl:grid-cols-[minmax(0,1fr)_20rem]">
      <fieldset
        disabled={creating()}
        class="flex min-w-0 flex-col gap-4"
        aria-label={t("newOrder.title")}
        onFocusOut={settle}
      >
        <Card title={t("checkout.market")}>
          <div class="flex flex-col gap-2 text-sm">
            <Show
              when={props.markets.length > 1}
              fallback={<p>{`${market().name} (${market().currency})`}</p>}
            >
              <SelectField
                hideLabel
                class="max-w-sm"
                label={t("checkout.market")}
                value={draft.market_id}
                options={props.markets.map((m) => ({
                  value: m.id,
                  label: `${m.name} (${m.currency})`,
                }))}
                onChange={changeMarket}
              />
            </Show>
            <p class="text-muted-foreground">
              {t("newOrder.language", { language: languageInText(market().default_locale) })}
            </p>
          </div>
        </Card>

        <Card title={t("nav.products")}>
          <div class="flex flex-col gap-4">
            <ItemSearch
              onPick={(line) => {
                const at = draft.lines.findIndex((l) => l.variant_id === line.variant_id);
                if (at < 0) setDraft("lines", draft.lines.length, { ...line, quantity: "1" });
                else setDraft("lines", at, "quantity", (q) => String((Number(q) || 0) + 1));
                settle();
              }}
            />
            <ul class="divide-y divide-border empty:hidden">
              <For each={draft.lines}>
                {(line, i) => {
                  const name = () => [line.name, line.variant].filter(Boolean).join(", ");
                  const unit = () => priced(line.variant_id)?.unit_price;
                  return (
                    <ItemRow
                      name={name()}
                      sku={line.sku}
                      image={line.image}
                      price={unit()}
                      quantity={line.quantity}
                      onQuantity={(value) => {
                        setDraft("lines", i(), "quantity", value);
                        if (validQuantity(value)) settle();
                      }}
                      error={quantityError(line)}
                      action={t("newOrder.removeItem", { name: name() })}
                      onAction={() => choose({ lines: draft.lines.filter((l) => l !== line) })}
                    />
                  );
                }}
              </For>
            </ul>
          </div>
        </Card>

        <CustomerCards
          draft={draft}
          countries={checkout()?.ship_to_countries ?? market().country_codes}
          tried={tried()}
          refused={refused}
          phoneProblem={phoneProblem()}
          loading={loading() !== undefined}
          onPick={(person) => void pickCustomer(person)}
          onType={setDraft}
          onChoose={choose}
          onAddress={(group, change) => {
            setDraft(group, change);
            if (change.country) settle();
          }}
        />

        <Show when={checkout() || !preview.isError}>
          <Card title={t("orders.shipping")}>
            <Show
              when={methods().length}
              fallback={
                <p class="text-sm text-muted-foreground">
                  {checkout() ? t("newOrder.noShipping") : t("common.loading")}
                </p>
              }
            >
              <fieldset class="flex min-w-0 flex-col gap-3">
                <legend class="sr-only">{t("orders.shipping")}</legend>
                <For each={methods().map((m) => m.id)}>
                  {(id) => {
                    const method = () => methods().find((m) => m.id === id);
                    return (
                      <Radio
                        name="shipping"
                        value={id}
                        checked={draft.method_id === id}
                        label={choiceLabel(method()?.name, method()?.price)}
                        description={method()?.description ?? undefined}
                        onChange={() => {
                          setDropped("");
                          choose({
                            method_id: id,
                            needs_point: method()?.needs_pickup_point ?? false,
                            point: null,
                          });
                        }}
                      />
                    );
                  }}
                </For>
                <Show when={pickup()}>
                  <div
                    ref={pointChoice}
                    class="flex flex-wrap items-center gap-3 rounded-md bg-subtle p-3 text-sm"
                  >
                    <p class="min-w-0 flex-1" role="status">
                      <Show when={draft.point} fallback={t("newOrder.noPoint")}>
                        {(p) => <span>{`${p().name}, ${p().street}, ${p().zip} ${p().city}`}</span>}
                      </Show>
                    </p>
                    <Show
                      when={pointList() ?? pointMap()}
                      fallback={<p>{t("newOrder.mapUnavailable")}</p>}
                    >
                      <Button onClick={() => setMapOpen(true)}>
                        {t(draft.point ? "newOrder.changePoint" : "newOrder.choosePoint")}
                      </Button>
                    </Show>
                  </div>
                </Show>
              </fieldset>
            </Show>
          </Card>

          <Card title={t("orders.payment")}>
            <Show
              when={payments().length}
              fallback={
                <p class="text-sm text-muted-foreground">
                  {checkout() ? t("newOrder.noPayment") : t("common.loading")}
                </p>
              }
            >
              <fieldset class="flex min-w-0 flex-col gap-3">
                <legend class="sr-only">{t("orders.payment")}</legend>
                <For each={payments().map((p) => p.kind)}>
                  {(kind) => {
                    const option = () => payments().find((p) => p.kind === kind);
                    return (
                      <Radio
                        name="payment"
                        value={kind}
                        checked={draft.payment === kind}
                        label={choiceLabel(
                          option()?.name,
                          option()?.fee.amount_minor ? option()?.fee : null,
                        )}
                        description={paymentHint(kind)}
                        onChange={() => {
                          setDropped("");
                          choose({ payment: kind });
                        }}
                      />
                    );
                  }}
                </For>
              </fieldset>
            </Show>
            <Show when={(checkout()?.payment_methods ?? []).some((p) => !p.selectable)}>
              <p class="mt-3 text-sm text-muted-foreground">{t("newOrder.codLater")}</p>
            </Show>
          </Card>
        </Show>
      </fieldset>

      <div class="min-w-0 @4xl:sticky @4xl:top-4">
        <Card labelledBy="new-order-summary" title={t("newOrder.summary")}>
          <div class="flex flex-col gap-4 text-sm">
            <Show when={checkout()} fallback={<p>{!preview.isError && t("common.loading")}</p>}>
              {(view) => (
                <dl
                  aria-busy={!settled()}
                  class="grid grid-cols-[minmax(0,1fr)_auto] gap-y-2 [&_dd]:figures [&_dd]:pl-4 [&_dd]:text-right"
                  classList={{ "opacity-60": !settled() || preview.isError }}
                >
                  <For each={view().cart.lines}>
                    {(line) => (
                      <>
                        <dt class="wrap-anywhere">
                          {line.quantity} × {line.product_name}
                          {line.variant_label && ` (${line.variant_label})`}
                        </dt>
                        <dd>{viewMoney(line.total)}</dd>
                      </>
                    )}
                  </For>
                  <Show when={view().shipping_method_id}>
                    <dt>{t("orders.shipping")}</dt>
                    <dd>{viewMoney(view().totals.shipping)}</dd>
                  </Show>
                  <Show when={view().totals.payment_fee.amount_minor}>
                    <dt>{t("chargeKinds.payment_fee")}</dt>
                    <dd>{viewMoney(view().totals.payment_fee)}</dd>
                  </Show>
                  <For each={exempt() ? [] : view().totals.vat}>
                    {(rate) => (
                      <>
                        <dt class="text-muted-foreground">
                          {t("newOrder.vatRate", { rate: rate.rate })}
                        </dt>
                        <dd class="text-muted-foreground">{viewMoney(rate.vat)}</dd>
                      </>
                    )}
                  </For>
                  <dt class="border-t border-border pt-2 text-base font-semibold text-heading">
                    {t(exempt() ? "newOrder.totalExempt" : "newOrder.total")}
                  </dt>
                  <dd
                    data-testid="new-order-total"
                    class="border-t border-border pt-2 text-base font-semibold text-heading"
                  >
                    {viewMoney(view().totals.total)}
                  </dd>
                </dl>
              )}
            </Show>
            <Show
              when={
                draft.buying &&
                checkout()?.company &&
                vatReasonKey(checkout()?.vat_decision.reason ?? "private_buyer")
              }
            >
              {(key) => <p>{t(key())}</p>}
            </Show>
            <div ref={alertBox} tabindex="-1" class="flex flex-col gap-4 outline-none empty:hidden">
              <Show when={dropped()}>
                <Alert tone="warning" live>
                  {dropped()}
                </Alert>
              </Show>
              <Show when={preview.isError && !notice()}>
                <Alert
                  tone="error"
                  actions={
                    refusal() ? undefined : (
                      <Button onClick={() => void preview.refetch()}>{t("common.retry")}</Button>
                    )
                  }
                >
                  {problemText(preview.error)} <PlanWay error={preview.error} />
                </Alert>
              </Show>
              <Show when={notice()}>
                {(n) => (
                  <Alert tone={n().tone} live>
                    {n().text} <PlanWay error={n().error} />
                  </Alert>
                )}
              </Show>
            </div>
            <p class="text-muted-foreground">{t("newOrder.termsNote")}</p>
            <Button
              block
              variant="confirm"
              aria-disabled={creating()}
              aria-busy={creating()}
              onClick={() => void create()}
            >
              {t(creating() ? "newOrder.creating" : "newOrder.create")}
            </Button>
          </div>
        </Card>
      </div>

      <Show when={mapOpen() && pointList()}>
        {(method) => (
          <PickupPoints
            marketId={draft.market_id}
            methodId={method().id}
            country={parcelCountry()}
            postcode={(draft.elsewhere ? draft.delivery : draft.billing).postal_code}
            streets={method().carrier !== "inpost_point"}
            onClose={pointChosen}
          />
        )}
      </Show>
      <Show when={mapOpen() && pointMap()}>
        {(widget) => (
          <PickupMap
            widget={widget()}
            country={parcelCountry()}
            onClose={({ point, unreadable }) => {
              if (!unreadable) return pointChosen(point);
              setMapOpen(false);
              stop("error", t("newOrder.mapUnreadable"));
            }}
          />
        )}
      </Show>
    </div>
  );
}
