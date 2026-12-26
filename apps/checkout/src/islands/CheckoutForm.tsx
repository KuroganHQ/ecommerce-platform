import { t } from "@platform/storefront-sdk/format";
import type {
  CheckoutAddress,
  CheckoutView,
  PaymentMethodKind,
  PickupPoint,
  PlaceOrderInput,
  ShippingOption,
} from "@platform/storefront-sdk/types";
import { createSignal, For, type JSX, onMount, Show } from "solid-js";
import {
  type CompanyValues,
  companyInput,
  companyValues,
  phoneProblem,
  type ReviewChoices,
  regionName,
  reviewFacts,
  vatLabel,
  vatNote,
} from "../lib/checkout-steps";
import { call } from "../lib/client";
import { couponProblem } from "../lib/coupon";
import { deliveryText } from "../lib/delivery";
import { loadPacketa, toPickupPoint } from "../lib/packeta";
import {
  forgetPlacement,
  openPaymentOrOrder,
  type Placement,
  sendPlacement,
  unknownOutcome,
} from "../lib/placement";
import { Button, Checkbox, headingClass, SelectField, sectionClass, TextField } from "../ui.tsx";
import DetailsSummary from "./DetailsSummary";
import DiscountCode, { keepTypedCode } from "./DiscountCode";
import HydratedControls from "./HydratedControls";
import PointList from "./PointList";

type M = Record<string, string>;

const PAID_ONLINE: M = {
  dpd_cz_point: "checkout.cod_dpd_box",
  inpost_point: "checkout.cod_inpost_point",
};

const STALE_CHOICES: ReadonlySet<string | null> = new Set([
  "unknown_shipping_method",
  "cod_not_allowed",
  "cod_not_at_this_point",
]);

const blank = (country: string): CheckoutAddress => ({
  name: "",
  company: null,
  street: "",
  city: "",
  postal_code: "",
  country,
  phone: null,
});

const complete = (a: CheckoutAddress) =>
  [a.name, a.street, a.city, a.postal_code].every((v) => v.trim() !== "");

/** The user-facing text for a problem+json code of the checkout API. */
export function checkoutProblem(m: M, code: string | null): string {
  switch (code) {
    case "cart_changed":
    case "price_changed":
      return t(m, "checkout.changed");
    case "insufficient_stock":
    case "out_of_stock":
    case "cart_unavailable":
    case "cart_empty":
      return t(m, "checkout.stock");
    case "order_already_placed":
      return t(m, "checkout.already_placed");
    case "pickup_point_gone":
      return t(m, "checkout.points_gone");
    case "cod_not_at_this_point":
      return t(m, "checkout.points_no_cash_here");
    case "pickup_point_country":
      return t(m, "checkout.points_other_country");
    case "ship_to_not_allowed":
      return t(m, "checkout.ship_to_not_allowed");
    case "company_name_required":
      return t(m, "checkout.company_name_required");
    case "invalid_registration_number":
      return t(m, "checkout.company_registration_invalid");
    case "invalid_tax_number":
      return t(m, "checkout.company_tax_invalid");
    case "invalid_vat_number":
      return t(m, "checkout.company_vat_invalid");
    case "legal_consent_required":
      return t(m, "checkout.required_legal");
    case "checkout_incomplete":
    case "unknown_shipping_method":
    case "pickup_point_required":
    case "cod_not_allowed":
    case "shipping_unavailable":
    case "payment_method_unavailable":
      return t(m, "checkout.incomplete");
    case "invalid_email":
      return t(m, "account.invalid_email");
    case "phone_required":
    case "phone_not_polish":
      return t(m, `checkout.${code}`);
    case "invalid_address":
    case "invalid_phone":
      return t(m, "address.invalid");
    default:
      return t(m, couponProblem(code) ?? "checkout.error");
  }
}

/** A fresh key per placement; a replay after an unknown outcome reuses it (A12). */
const newKey = () =>
  typeof crypto.randomUUID === "function"
    ? crypto.randomUUID()
    : Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) =>
        b.toString(16).padStart(2, "0"),
      ).join("");

export default function CheckoutForm(
  props: { m: M; locale: string; initial: CheckoutView; shopUrl: string } & (
    | { mode: "isolated" }
    | {
        mode: "same-origin";
        pageToken: string;
        choices: ReviewChoices | null;
        refusal: string | null;
      }
  ),
) {
  const m = props.m;
  const isolated = props.mode === "isolated";
  const pageToken = props.mode === "same-origin" ? props.pageToken : "";
  const choices = props.mode === "same-origin" ? props.choices : null;
  const refusal = props.mode === "same-origin" ? props.refusal : null;
  const [view, setView] = createSignal(props.initial);
  const firstCountry = () => props.initial.ship_to_countries[0] ?? "CZ";
  const [email, setEmail] = createSignal(props.initial.email ?? "");
  const [phone, setPhone] = createSignal(props.initial.phone ?? "");
  const [billing, setBilling] = createSignal<CheckoutAddress>(
    props.initial.billing_address ?? blank(firstCountry()),
  );
  const [elsewhere, setElsewhere] = createSignal(props.initial.shipping_address != null);
  const [delivery, setDelivery] = createSignal<CheckoutAddress>(
    props.initial.shipping_address ?? blank(firstCountry()),
  );
  const [company, setCompany] = createSignal(companyValues(props.initial.company));
  const updCompany = (change: Partial<CompanyValues>) => setCompany({ ...company(), ...change });
  const [terms, setTerms] = createSignal(choices?.acceptTerms ?? false);
  const [withdrawal, setWithdrawal] = createSignal(choices?.acceptWithdrawal ?? false);
  const [marketing, setMarketing] = createSignal(choices?.emailMarketing ?? false);
  const [reviews, setReviews] = createSignal(choices?.reviewInvites ?? false);
  const [note, setNote] = createSignal(choices?.notes ?? "");
  const [code, setCode] = createSignal("");
  const [codeProblem, setCodeProblem] = createSignal("");
  /** A pickup-point method the customer chose but has no point for yet. */
  const [pendingPickup, setPendingPickup] = createSignal<string | null>(null);
  const [changingPoint, setChangingPoint] = createSignal(refusal === "pickup_point_gone");
  const [saving, setSaving] = createSignal(false);
  const [placing, setPlacing] = createSignal(false);
  const [error, setError] = createSignal(refusal ? checkoutProblem(m, refusal) : "");
  const [notice, setNotice] = createSignal("");
  const [touched, setTouched] = createSignal(false);
  let errorAlert: HTMLParagraphElement | undefined;
  let phoneField: HTMLInputElement | undefined;
  if (refusal) onMount(() => errorAlert?.focus());
  let sent = false;
  /** A placement whose outcome is unknown, replayed as is on the next click. */
  // An open cart means no order came of an earlier placement: nothing to resume (a converted
  // cart shows the empty page, whose ResumePlacement replays a kept placement).
  let pending: Placement | null = null;
  if (isolated) onMount(forgetPlacement);

  const region = regionName(props.locale);
  const countries = () => view().ship_to_countries.map((c) => ({ value: c, label: region(c) }));
  const shipTo = () => (elsewhere() ? delivery() : billing());
  const pointAbroad = () => {
    const point = selectedMethod()?.has_point_list ? view().pickup_point : null;
    return point != null && point.country !== shipTo().country;
  };
  const listOpen = () =>
    changingPoint() || Boolean(pendingPickup()) || !view().pickup_point || pointAbroad();
  const noCashAtPoint = () =>
    Boolean(selectedMethod()?.has_point_list && selectedMethod()?.cod_allowed);
  const facts = () => reviewFacts(view(), region);
  const selectedMethod = () =>
    view().shipping_methods.find((s) => s.id === view().shipping_method_id) ?? null;

  const paidOnline = () => PAID_ONLINE[selectedMethod()?.carrier ?? ""];

  /** Saves one step; the answer is the recomputed checkout. */
  async function put(
    path: string,
    body: unknown,
    report: (problem: string) => void = setError,
  ): Promise<boolean> {
    setSaving(true);
    setError("");
    try {
      const r = await call<CheckoutView>("PUT", `/_p/checkout/${path}`, body);
      if (r.ok && r.data) {
        setView(r.data);
        return true;
      }
      if (r.code !== "stale_page") report(checkoutProblem(m, r.code));
      if (STALE_CHOICES.has(r.code)) await refresh();
      return false;
    } finally {
      setSaving(false);
    }
  }

  async function refresh() {
    const fresh = await call<CheckoutView>("GET", "/_p/checkout");
    if (!fresh.ok || !fresh.data) return;
    const offered = fresh.data.shipping_methods;
    if (!offered.some((s) => s.id === pendingPickup())) setPendingPickup(null);
    setView(fresh.data);
  }

  async function chooseShipping(s: ShippingOption) {
    setNotice("");
    setChangingPoint(false);
    if (!s.needs_pickup_point) {
      setPendingPickup(null);
      await put("shipping", { method_id: s.id });
      return;
    }
    // Pickup points: the widget first; the method is saved together with the point.
    setPendingPickup(s.id);
    if (!s.has_point_list) await openWidget(s.id);
  }

  async function openWidget(methodId: string) {
    const widget = view().packeta;
    const Packeta = widget ? await loadPacketa(widget.script_url).catch(() => null) : null;
    if (!widget || !Packeta) {
      setError(t(m, "checkout.pickup_unavailable"));
      return;
    }
    Packeta.Widget.pick(
      widget.api_key,
      async (raw) => {
        const point: PickupPoint | null = toPickupPoint(raw);
        if (!point) return;
        if (await put("shipping", { method_id: methodId, pickup_point: point })) {
          setPendingPickup(null);
        }
      },
      { country: shipTo().country.toLowerCase(), language: props.locale.slice(0, 2) },
    );
  }

  async function choosePoint(method: ShippingOption, point: PickupPoint) {
    const cash = view().payment_method === "cod";
    setNotice("");
    if (!(await put("shipping", { method_id: method.id, pickup_point: point }))) return false;
    setPendingPickup(null);
    setChangingPoint(false);
    if (cash && !view().payment_method) setNotice(t(m, "checkout.points_no_cash_here"));
    document.getElementById("co-change-point")?.focus();
    return true;
  }

  async function choosePayment(kind: PaymentMethodKind) {
    setNotice("");
    await put("payment", { method: kind });
  }

  function typeCode(typed: string) {
    setCode(typed);
    setCodeProblem("");
    keepTypedCode(typed.trim());
  }

  async function changeCode(next: string | null) {
    const removed = view().cart.coupon?.code ?? "";
    setNotice("");
    setCodeProblem("");
    if (!(await put("coupon", { code: next }, next === null ? setError : setCodeProblem)))
      return false;
    typeCode("");
    const applied = view().cart.coupon?.code;
    setNotice(
      applied
        ? t(m, "checkout.coupon_applied", { code: applied })
        : t(m, "checkout.coupon_removed", { code: removed }),
    );
    return true;
  }

  /** Saving disables the fieldset and replaces its options. Return keyboard focus to the choice. */
  async function keepChoiceFocus(input: HTMLInputElement, save: () => Promise<void>) {
    const focused =
      document.activeElement instanceof HTMLInputElement &&
      document.activeElement.name === input.name;
    const { name, value } = input;
    await save();
    if (focused && document.activeElement === document.body) {
      for (const candidate of document.getElementsByName(name)) {
        if (candidate instanceof HTMLInputElement && candidate.value === value) {
          candidate.focus();
          break;
        }
      }
    }
  }

  const emailValid = () => /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email().trim());
  const phoneError = () => {
    const code = phoneProblem(view());
    const unchanged = phone().trim() === (view().phone ?? "");
    return code && touched() && unchanged ? checkoutProblem(m, code) : undefined;
  };
  const addressesValid = () => complete(billing()) && (!elsewhere() || complete(delivery()));

  /** Sends a placement; an unknown outcome keeps it for an exact replay (A12). */
  async function submit(p: Placement) {
    const r = await sendPlacement(p);
    if (r.ok && r.data) {
      openPaymentOrOrder(r.data);
      return;
    }
    if (r.code === "stale_page") return;
    setPlacing(false);
    pending = unknownOutcome(r) ? p : null;
    setError(checkoutProblem(m, r.code));
    if (r.code === "pickup_point_gone") setChangingPoint(true);
    if (
      couponProblem(r.code) ||
      ["cart_changed", "price_changed", "checkout_incomplete", "cod_not_at_this_point"].includes(
        r.code ?? "",
      )
    )
      await refresh();
  }

  function unplaceable(v: CheckoutView): string | null {
    if (isolated && (!emailValid() || !addressesValid())) return t(m, "checkout.incomplete");
    if (!v.shipping_method_id || !v.payment_method) return t(m, "checkout.incomplete");
    if (pendingPickup() || (selectedMethod()?.needs_pickup_point && !v.pickup_point))
      return t(m, "checkout.pickup_missing");
    if (pointAbroad()) return t(m, "checkout.points_other_country");
    if (code().trim() && !codeProblem()) return t(m, "checkout.coupon_unapplied");
    if (!terms() || !withdrawal()) return t(m, "checkout.required_legal");
    return null;
  }

  function place(e: SubmitEvent) {
    if (isolated) {
      e.preventDefault();
      void placeIsolated();
      return;
    }
    if (sent || saving()) return e.preventDefault();
    setError("");
    const phoneCode = phoneProblem(view());
    const problem = phoneCode ? checkoutProblem(m, phoneCode) : unplaceable(view());
    if (problem) {
      e.preventDefault();
      return setError(problem);
    }
    sent = true;
    keepTypedCode("");
    setPlacing(true);
  }

  async function placeIsolated() {
    setTouched(true);
    setError("");
    setNotice("");
    if (pending) {
      setPlacing(true);
      return submit(pending);
    }
    const problem = unplaceable(view());
    if (problem) return setError(problem);
    setPlacing(true);
    const shown = view().totals.total.formatted;
    const ok =
      (await put("contact", { email: email().trim(), phone: phone().trim() || null })) &&
      (await put("addresses", {
        billing: billing(),
        shipping: elsewhere() ? delivery() : null,
        company: companyInput(company(), billing().country),
      }));
    if (!ok) return setPlacing(false);
    const now = view();
    const phoneCode = phoneProblem(now);
    if (phoneCode) {
      setPlacing(false);
      setError(checkoutProblem(m, phoneCode));
      phoneField?.focus();
      return;
    }
    const gone = unplaceable(now);
    if (gone) {
      setPlacing(false);
      return setError(gone);
    }
    // The delivery country sets the VAT (A3): a different total must be seen before ordering.
    if (now.totals.total.formatted !== shown) {
      setPlacing(false);
      return setNotice(t(m, "checkout.price_updated"));
    }
    keepTypedCode("");
    await submit({ key: newKey(), at: Date.now(), body: placement(now) });
  }

  const placement = (v: CheckoutView): PlaceOrderInput => ({
    version: v.cart.version,
    total_minor: v.totals.total.amount_minor,
    accept_terms: true,
    accept_withdrawal: true,
    email_marketing: marketing(),
    review_invites: reviews(),
    notes: note().trim() || null,
  });

  const section = sectionClass;
  const h2 = `mb-3 ${headingClass}`;
  const option =
    "flex cursor-pointer items-start gap-3 rounded-md border border-border p-3 has-[:checked]:border-identity has-[:checked]:bg-identity-wash has-[:disabled]:cursor-not-allowed has-[:disabled]:opacity-60";

  const addressFields = (
    a: () => CheckoutAddress,
    set: (v: CheckoutAddress) => void,
    idPrefix: string,
  ): JSX.Element => {
    const upd = <K extends keyof CheckoutAddress>(k: K, v: CheckoutAddress[K]) =>
      set({ ...a(), [k]: v });
    const err = (v: string) => (touched() && !v.trim() ? t(m, "address.invalid") : undefined);
    // Plain names and standard tokens: keyword-matching managers (Bitwarden) read name, id,
    // label and autocomplete as one string, so `billing`/`section-*` there turns every field
    // into an address match (city got the street). The separate delivery address carries the
    // standard `shipping` token so browsers keep it apart.
    const ac = (token: string) => (idPrefix === "shipping" ? `shipping ${token}` : token);
    return (
      <div class="grid gap-3 sm:grid-cols-2">
        <TextField
          class="sm:col-span-2"
          label={t(m, "address.name")}
          name="name"
          autocomplete={ac("name")}
          required
          value={a().name}
          onChange={(v) => upd("name", v)}
          error={err(a().name)}
        />
        <TextField
          class="sm:col-span-2"
          label={t(m, "address.company")}
          name="organization"
          autocomplete={ac("organization")}
          value={a().company ?? ""}
          onChange={(v) => upd("company", v || null)}
        />
        <TextField
          class="sm:col-span-2"
          label={t(m, "address.street")}
          name="street-address"
          autocomplete={ac("street-address")}
          required
          value={a().street}
          onChange={(v) => upd("street", v)}
          error={err(a().street)}
        />
        <TextField
          label={t(m, "address.postal_code")}
          name="postal-code"
          autocomplete={ac("postal-code")}
          required
          value={a().postal_code}
          onChange={(v) => upd("postal_code", v)}
          error={err(a().postal_code)}
        />
        <TextField
          label={t(m, "address.city")}
          name="city"
          autocomplete={ac("address-level2")}
          required
          value={a().city}
          onChange={(v) => upd("city", v)}
          error={err(a().city)}
        />
        <SelectField
          class="sm:col-span-2"
          label={t(m, "address.country")}
          name="country"
          autocomplete={ac("country")}
          value={a().country}
          options={countries()}
          onChange={(v) => upd("country", v)}
        />
      </div>
    );
  };

  return (
    <form
      method={isolated ? undefined : "post"}
      action={isolated ? undefined : "/checkout/place-order"}
      noValidate
      onSubmit={place}
    >
      <Show when={!isolated}>
        <input type="hidden" name="_pt" value={pageToken} />
        <input type="hidden" name="version" value={view().cart.version} />
        <input type="hidden" name="total_minor" value={view().totals.total.amount_minor} />
      </Show>
      <HydratedControls class="grid gap-6 md:grid-cols-[1fr_20rem] md:items-start">
        <div class="grid min-w-0 gap-5">
          <Show
            when={isolated}
            fallback={
              <>
                <DetailsSummary
                  m={m}
                  locale={props.locale}
                  view={view()}
                  step="contact"
                  editHref="/checkout?edit=contact"
                />
                <DetailsSummary
                  m={m}
                  locale={props.locale}
                  view={view()}
                  step="addresses"
                  editHref="/checkout?edit=addresses"
                />
              </>
            }
          >
            <section aria-labelledby="co-contact" class={section}>
              <h2 id="co-contact" class={h2}>
                1. {t(m, "checkout.contact")}
              </h2>
              <div class="grid gap-3 sm:grid-cols-2">
                <TextField
                  label={t(m, "account.email")}
                  type="email"
                  name="email"
                  autocomplete="email"
                  required
                  value={email()}
                  onChange={setEmail}
                  description={t(m, "checkout.email_hint")}
                  error={touched() && !emailValid() ? t(m, "account.invalid_email") : undefined}
                />
                <TextField
                  ref={(field) => {
                    phoneField = field;
                  }}
                  label={t(m, phoneProblem(view()) ? "address.phone_required" : "address.phone")}
                  type="tel"
                  name="tel"
                  autocomplete="tel"
                  required={phoneProblem(view()) !== null}
                  value={phone()}
                  onChange={setPhone}
                  error={phoneError()}
                />
              </div>
            </section>

            <section aria-labelledby="co-address" class={section}>
              <h2 id="co-address" class={h2}>
                2. {t(m, "checkout.address")}
              </h2>
              {addressFields(billing, setBilling, "billing")}
              <Checkbox
                class="mt-4"
                label={t(m, "checkout.company_buying")}
                checked={company().buying}
                onChange={(buying) => updCompany({ buying })}
              />
              <Show when={company().buying}>
                <fieldset class="mt-4 grid gap-3 border-t border-border pt-4 sm:grid-cols-2">
                  <legend class="sr-only">{t(m, "checkout.company_buying")}</legend>
                  <TextField
                    label={t(m, "checkout.company_registration")}
                    name="company_registration"
                    required={["CZ", "SK"].includes(billing().country)}
                    value={company().registration}
                    onChange={(registration) => updCompany({ registration })}
                  />
                  <Show when={billing().country === "SK"}>
                    <TextField
                      label={t(m, "checkout.company_tax")}
                      description={t(m, "checkout.company_tax_hint")}
                      name="company_tax"
                      required
                      value={company().tax}
                      onChange={(tax) => updCompany({ tax })}
                    />
                  </Show>
                  <TextField
                    class="sm:col-span-2"
                    label={t(m, "checkout.company_vat")}
                    description={t(m, "checkout.company_vat_hint")}
                    name="company_vat"
                    value={company().vat}
                    onChange={(vat) => updCompany({ vat })}
                  />
                </fieldset>
              </Show>
              <Checkbox
                class="mt-4"
                label={t(m, "checkout.ship_elsewhere")}
                checked={elsewhere()}
                onChange={setElsewhere}
              />
              <Show when={elsewhere()}>
                <fieldset class="mt-4 border-t border-border pt-4">
                  <legend class="mb-2 text-sm font-semibold">
                    {t(m, "checkout.delivery_address")}
                  </legend>
                  {addressFields(delivery, setDelivery, "shipping")}
                </fieldset>
              </Show>
            </section>
          </Show>

          <section aria-labelledby="co-shipping" class={section}>
            <h2 id="co-shipping" class={h2}>
              3. {t(m, "checkout.shipping")}
            </h2>
            <fieldset class="grid gap-2" aria-labelledby="co-shipping" disabled={saving()}>
              <For each={view().shipping_methods}>
                {(s) => (
                  <label class={option}>
                    <input
                      type="radio"
                      name="shipping"
                      class="mt-1 size-4 accent-[var(--color-identity)]"
                      value={s.id}
                      checked={(pendingPickup() ?? view().shipping_method_id) === s.id}
                      disabled={s.price == null}
                      onChange={(e) =>
                        void keepChoiceFocus(e.currentTarget, () => chooseShipping(s))
                      }
                    />
                    <span class="grid flex-1 gap-0.5">
                      <span class="flex justify-between gap-2 font-semibold">
                        <span>{s.name}</span>
                        <span class="tabular-nums">
                          {s.price == null
                            ? t(m, "checkout.shipping_unavailable")
                            : s.price.amount_minor === 0
                              ? t(m, "checkout.free")
                              : s.price.formatted}
                        </span>
                      </span>
                      <Show when={deliveryText(m, props.locale, s)}>
                        {(dates) => <span class="text-sm">{dates()}</span>}
                      </Show>
                      <Show when={s.description}>
                        <span class="text-sm text-muted-foreground">{s.description}</span>
                      </Show>
                    </span>
                  </label>
                )}
              </For>
            </fieldset>
            <Show when={pickupMethod(view(), pendingPickup())}>
              {(method) => (
                <div class="mt-3 grid gap-2 rounded-md bg-muted p-3 text-sm">
                  <Show
                    when={!pendingPickup() && view().pickup_point}
                    fallback={<p>{t(m, "checkout.pickup_missing")}</p>}
                  >
                    {(p) => (
                      <p data-testid="pickup-point">
                        <span class="font-semibold">{t(m, "checkout.pickup_selected")}:</span>{" "}
                        {p().name}, {p().street}, {p().zip} {p().city}
                      </p>
                    )}
                  </Show>
                  <Show
                    when={method().has_point_list}
                    fallback={
                      <div>
                        <Button variant="secondary" onClick={() => void openWidget(method().id)}>
                          {view().pickup_point && !pendingPickup()
                            ? t(m, "checkout.pickup_change")
                            : t(m, "checkout.pickup_choose")}
                        </Button>
                      </div>
                    }
                  >
                    <Show when={!pendingPickup() && pointAbroad()}>
                      <p role="status">{t(m, "checkout.points_other_country")}</p>
                    </Show>
                    <Show when={!pendingPickup() && view().pickup_point}>
                      <div>
                        <Button
                          id="co-change-point"
                          aria-expanded={listOpen()}
                          onClick={() => setChangingPoint(!changingPoint())}
                        >
                          {t(m, "checkout.pickup_change")}
                        </Button>
                      </div>
                    </Show>
                    <Show when={listOpen()}>
                      <PointList
                        m={m}
                        locale={props.locale}
                        methodId={method().id}
                        country={shipTo().country}
                        postcode={shipTo().postal_code}
                        streets={method().carrier !== "inpost_point"}
                        offersCash={
                          method().cod_allowed &&
                          view().payment_methods.some((p) => p.kind === "cod")
                        }
                        disabled={saving()}
                        problem={error()}
                        onChoose={(point) => choosePoint(method(), point)}
                      />
                    </Show>
                  </Show>
                </div>
              )}
            </Show>
            <Show when={!isolated && phoneProblem(view())}>
              {(code) => (
                <div class="mt-3 grid gap-2 rounded-md bg-muted p-3 text-sm">
                  <p>{checkoutProblem(m, code())}</p>
                  <a
                    href={`/checkout?edit=contact&error=${code()}`}
                    class="inline-flex h-control items-center justify-self-start text-identity-ink underline"
                  >
                    {t(m, "address.edit")}: {t(m, "checkout.contact")}
                  </a>
                </div>
              )}
            </Show>
          </section>

          <section aria-labelledby="co-payment" class={section}>
            <h2 id="co-payment" class={h2}>
              4. {t(m, "checkout.payment")}
            </h2>
            <fieldset class="grid gap-2" aria-labelledby="co-payment" disabled={saving()}>
              <For each={view().payment_methods}>
                {(p) => (
                  <label class={option}>
                    <input
                      type="radio"
                      name="payment"
                      class="mt-1 size-4 accent-[var(--color-identity)]"
                      value={p.kind}
                      checked={view().payment_method === p.kind}
                      disabled={!p.selectable}
                      onChange={(e) =>
                        void keepChoiceFocus(e.currentTarget, () => choosePayment(p.kind))
                      }
                    />
                    <span class="grid flex-1 gap-0.5">
                      <span class="flex justify-between gap-2 font-semibold">
                        <span>{p.name}</span>
                        <Show when={p.fee.amount_minor > 0}>
                          <span class="tabular-nums">+{p.fee.formatted}</span>
                        </Show>
                      </span>
                      <Show when={p.ways}>
                        <span class="text-sm text-muted-foreground">{p.ways}</span>
                      </Show>
                      <Show when={p.kind === "cod" && p.selectable && paidOnline()}>
                        {(words) => (
                          <span class="text-sm text-muted-foreground">{t(m, words())}</span>
                        )}
                      </Show>
                      <Show when={!p.selectable}>
                        <span class="text-sm text-muted-foreground">
                          {t(
                            m,
                            noCashAtPoint()
                              ? "checkout.points_no_cash_here"
                              : "checkout.cod_needs_shipping",
                          )}
                        </span>
                      </Show>
                    </span>
                  </label>
                )}
              </For>
            </fieldset>
          </section>

          <section aria-labelledby="co-review" class={section}>
            <h2 id="co-review" class={h2}>
              5. {t(m, "checkout.review")}
            </h2>
            <div class="grid gap-3">
              <div class="flex flex-wrap items-start gap-x-2">
                <Checkbox
                  label={t(m, "checkout.accept_terms")}
                  name="accept_terms"
                  value="1"
                  checked={terms()}
                  onChange={setTerms}
                />
                <a
                  href={view().legal.terms_url}
                  target="_blank"
                  rel="noopener"
                  class="text-sm text-identity-ink underline"
                >
                  {t(m, "legal.terms")}
                </a>
              </div>
              <div class="flex flex-wrap items-start gap-x-2">
                <Checkbox
                  label={t(m, "checkout.accept_withdrawal")}
                  name="accept_withdrawal"
                  value="1"
                  checked={withdrawal()}
                  onChange={setWithdrawal}
                />
                <a
                  href={view().legal.withdrawal_url}
                  target="_blank"
                  rel="noopener"
                  class="text-sm text-identity-ink underline"
                >
                  {t(m, "checkout.withdrawal_info")}
                </a>
              </div>
              <fieldset class="grid gap-3 border-t border-border pt-3">
                <legend class="mb-1 text-sm text-muted-foreground">
                  {t(m, "checkout.optional")}
                </legend>
                <Checkbox
                  label={t(m, "checkout.marketing")}
                  description={t(m, "consent.email_marketing_hint")}
                  name="email_marketing"
                  value="1"
                  checked={marketing()}
                  onChange={setMarketing}
                />
                <Checkbox
                  label={t(m, "checkout.reviews")}
                  name="review_invites"
                  value="1"
                  checked={reviews()}
                  onChange={setReviews}
                />
              </fieldset>
              <TextField
                label={t(m, "checkout.note")}
                name="notes"
                multiline
                rows={2}
                maxLength={1000}
                value={note()}
                onChange={setNote}
              />
            </div>
          </section>
        </div>

        <aside aria-labelledby="co-summary" class={`${section} md:sticky md:top-4`}>
          <h2 id="co-summary" class={h2}>
            {t(m, "checkout.summary")}
          </h2>
          <ul class="grid gap-2 text-sm">
            <For each={view().cart.lines}>
              {(l) => (
                <li class="flex justify-between gap-2">
                  <span>
                    {l.quantity}× {l.product_name}
                    <Show when={l.variant_label}>
                      <span class="text-muted-foreground"> ({l.variant_label})</span>
                    </Show>
                  </span>
                  <span class="tabular-nums">{l.total.formatted}</span>
                </li>
              )}
            </For>
          </ul>
          <a href={props.shopUrl} class="mt-2 inline-block text-sm text-identity-ink underline">
            {t(m, "checkout.edit_cart")}
          </a>
          <DiscountCode
            m={m}
            coupon={view().cart.coupon}
            typed={code()}
            problem={codeProblem()}
            busy={saving() || placing()}
            onType={typeCode}
            onChange={changeCode}
          />
          <dl class="mt-3 grid gap-1 border-t border-border pt-3 text-sm">
            <Row label={t(m, "checkout.subtotal")} value={view().totals.subtotal.formatted} />
            <Show when={view().totals.discount.amount_minor > 0}>
              <Row
                class="text-sale"
                label={`${t(m, "cart.discount")}${view().cart.coupon ? ` (${view().cart.coupon?.code})` : ""}`}
                value={`−${view().totals.discount.formatted}`}
              />
            </Show>
            <Row label={t(m, "checkout.shipping")} value={view().totals.shipping.formatted} />
            <Show when={view().totals.payment_fee.amount_minor !== 0}>
              <Row
                label={t(m, "checkout.payment_fee")}
                value={view().totals.payment_fee.formatted}
              />
            </Show>
            <For each={view().totals.vat}>
              {(r) => (
                <Row
                  class="text-muted-foreground"
                  label={vatLabel(m, view().vat_decision, r.rate)}
                  value={r.vat.formatted}
                />
              )}
            </For>
            <div class="mt-1 flex justify-between border-t border-border pt-2 text-base font-bold">
              <dt>{t(m, "cart.total")}</dt>
              <dd class="tabular-nums" data-testid="checkout-total">
                {view().totals.total.formatted}
              </dd>
            </div>
          </dl>
          <div aria-live="polite" class="mt-3 grid gap-2 text-sm">
            <Show when={vatNote(view())}>
              {(note) => <p data-testid="vat-note">{t(m, note())}</p>}
            </Show>
            <Show when={notice()}>
              <p role="status" class="rounded-md bg-identity-wash p-2">
                {notice()}
              </p>
            </Show>
          </div>
          <Show when={error()}>
            <p
              ref={errorAlert}
              role="alert"
              tabIndex={-1}
              class="mt-3 rounded-md border border-sale p-2 text-sm text-sale"
            >
              {error()}
            </p>
          </Show>
          <Show when={!isolated}>
            <dl id="co-facts" class="mt-3 grid gap-2 border-t border-border pt-3 text-sm">
              <Fact label={t(m, "checkout.shipping")} value={facts().method} />
              <Show when={facts().destination}>
                {(d) => <Fact label={t(m, d().label)} value={d().line} />}
              </Show>
              <Fact label={t(m, "checkout.payment")} value={facts().payment} />
            </dl>
            <p id="co-confirmation" class="mt-3 text-sm font-semibold [overflow-wrap:anywhere]">
              {t(m, "checkout.confirmation_to", { email: facts().email ?? "" })}
            </p>
          </Show>
          <button
            type="submit"
            aria-describedby={isolated ? undefined : "co-confirmation co-facts"}
            class="mt-4 h-12 w-full rounded-md bg-buy px-4 font-display font-bold text-on-buy hover:bg-buy-hover disabled:cursor-not-allowed disabled:opacity-60"
            disabled={placing() || saving()}
            aria-busy={placing() || undefined}
          >
            {placing() ? t(m, "checkout.placing") : t(m, "checkout.place")}
          </button>
        </aside>
      </HydratedControls>
    </form>
  );
}

function Fact(props: { label: string; value: string | null }) {
  return (
    <Show when={props.value}>
      {(value) => (
        <div class="grid gap-0.5">
          <dt class="text-muted-foreground">{props.label}</dt>
          <dd class="[overflow-wrap:anywhere]">{value()}</dd>
        </div>
      )}
    </Show>
  );
}

function pickupMethod(v: CheckoutView, pending: string | null): ShippingOption | undefined {
  const id = pending ?? v.shipping_method_id;
  return v.shipping_methods.find((s) => s.id === id && s.needs_pickup_point);
}

function Row(props: { label: string; value: string; class?: string }) {
  return (
    <div class={`flex justify-between gap-2 ${props.class ?? ""}`}>
      <dt>{props.label}</dt>
      <dd class="tabular-nums">{props.value}</dd>
    </div>
  );
}
