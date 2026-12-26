import type { Schemas } from "./api.ts";
import { minorToInput, parseMoney } from "./money.ts";

export interface ShippingForm {
  carrier: Schemas["Carrier"];
  names: Record<string, string>;
  descriptions: Record<string, string>;
  price: string;
  freeOver: string;
  tiers: { kg: string; price: string }[];
  cod: boolean;
  codFee: string;
  active: boolean;
  position: string;
  deliveryFrom: string;
  deliveryTo: string;
  recorded: boolean;
}

export const takesCounterPayment = (carrier: Schemas["Carrier"], cod: boolean, active: boolean) =>
  carrier === "personal_pickup" && cod && active;

export const recordingUnconfirmed = (method: Schemas["ShippingMethod"]) =>
  takesCounterPayment(method.carrier, method.cod_allowed, method.active) &&
  !method.counter_recording_confirmed_at;

export function recordingAsk(
  form: ShippingForm,
  method?: Schemas["ShippingMethod"],
): "optional" | "required" | undefined {
  if (!takesCounterPayment(form.carrier, form.cod, form.active)) return undefined;
  if (method?.counter_recording_confirmed_at) return undefined;
  return method && recordingUnconfirmed(method) ? "optional" : "required";
}

export function shippingForm(method?: Schemas["ShippingMethod"]): ShippingForm {
  return {
    carrier: method?.carrier ?? "packeta_pickup",
    names: { ...method?.name_i18n },
    descriptions: { ...method?.description_i18n },
    price: minorToInput(method?.price_minor ?? 0),
    freeOver: minorToInput(method?.free_over_minor),
    tiers:
      method?.weight_tiers.map((tier) => ({
        kg: String(tier.up_to_g / 1000),
        price: minorToInput(tier.price_minor),
      })) ?? [],
    cod: method?.cod_allowed ?? false,
    codFee: minorToInput(method?.cod_fee_minor ?? 0),
    active: method?.active ?? true,
    position: String(method?.position ?? 0),
    deliveryFrom: String(method?.delivery_days?.from ?? ""),
    deliveryTo: String(method?.delivery_days?.to ?? ""),
    recorded: false,
  };
}

export function kilograms(grams: number, locale: string): string {
  return `${new Intl.NumberFormat(locale, { maximumFractionDigits: 3 }).format(grams / 1000)}\u00a0kg`;
}

export function cleanTranslations(values: Record<string, string>): Record<string, string> {
  return Object.fromEntries(
    Object.entries(values)
      .map(([key, value]) => [key, value.trim()])
      .filter(([, value]) => value !== ""),
  );
}

/** `undefined` when the two fields do not make a range. */
function deliveryDays(from: string, to: string): Schemas["DeliveryDays"] | null | undefined {
  const texts = [from.trim(), to.trim()];
  if (texts.every((text) => text === "")) return null;
  if (!texts.every((text) => /^\d{1,2}$/.test(text))) return undefined;
  const days = { from: Number(from), to: Number(to) };
  return days.from <= days.to && days.to <= 60 ? days : undefined;
}

export function shippingInput(
  form: ShippingForm,
  marketId: string,
): Schemas["ShippingMethodInput"] | null {
  const price = parseMoney(form.price);
  const freeOver = form.freeOver.trim() === "" ? null : parseMoney(form.freeOver);
  const codFee = form.cod ? parseMoney(form.codFee) : 0;
  const position = Number(form.position);
  const names = cleanTranslations(form.names);
  const delivery = deliveryDays(form.deliveryFrom, form.deliveryTo);
  if (
    !marketId ||
    !Object.keys(names).length ||
    price === null ||
    codFee === null ||
    delivery === undefined ||
    (form.freeOver.trim() !== "" && freeOver === null) ||
    !/^-?\d+$/.test(form.position) ||
    !Number.isInteger(position) ||
    position < -2147483648 ||
    position > 2147483647
  )
    return null;
  const tiers: Schemas["WeightTier"][] = [];
  let previous = 0;
  for (const row of form.tiers) {
    const amount = parseMoney(row.price);
    if (!/^\d{1,6}([.,]\d{1,3})?$/.test(row.kg.trim()) || amount === null) return null;
    const grams = Math.round(Number(row.kg.trim().replace(",", ".")) * 1000);
    if (grams <= previous) return null;
    tiers.push({ up_to_g: grams, price_minor: amount });
    previous = grams;
  }
  return {
    market_id: marketId,
    carrier: form.carrier,
    name_i18n: names,
    description_i18n: cleanTranslations(form.descriptions),
    price_minor: price,
    free_over_minor: freeOver,
    weight_tiers: tiers,
    cod_allowed: form.cod,
    cod_fee_minor: codFee,
    active: form.active,
    position,
    delivery_days: delivery,
    ...(form.recorded && { counter_recording_confirmed: true }),
  };
}
