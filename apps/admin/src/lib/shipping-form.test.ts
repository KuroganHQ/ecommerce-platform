import { describe, expect, it } from "vitest";
import type { Schemas } from "./api.ts";
import {
  cleanTranslations,
  kilograms,
  recordingAsk,
  shippingForm,
  shippingInput,
} from "./shipping-form.ts";

describe("shipping form", () => {
  const valid = () => ({ ...shippingForm(), names: { cs: " Doprava ", en: "" } });
  it("converts decimal money, omits blank names and clears a disabled COD fee", () => {
    expect(
      shippingInput({ ...valid(), price: "12,50", freeOver: "100", codFee: "invalid" }, "market"),
    ).toMatchObject({
      market_id: "market",
      name_i18n: { cs: "Doprava" },
      price_minor: 1250,
      free_over_minor: 10000,
      cod_fee_minor: 0,
      weight_tiers: [],
    });
  });
  it("preserves zero thresholds and validates COD prices", () => {
    expect(
      shippingInput({ ...valid(), freeOver: "0", cod: true, codFee: "1.25" }, "m"),
    ).toMatchObject({ free_over_minor: 0, cod_fee_minor: 125 });
    expect(shippingInput({ ...valid(), cod: true, codFee: "" }, "m")).toBeNull();
  });
  it("requires positive, strictly ascending weights in kilograms, exact to a gram", () => {
    for (const kg of ["0", "-1", "1.2345", "", "x", "9007199254740992"]) {
      expect(shippingInput({ ...valid(), tiers: [{ kg, price: "1" }] }, "m")).toBeNull();
    }
    expect(
      shippingInput(
        {
          ...valid(),
          tiers: [
            { kg: "5", price: "1" },
            { kg: "5,0", price: "2" },
          ],
        },
        "m",
      ),
    ).toBeNull();
    expect(
      shippingInput(
        {
          ...valid(),
          tiers: [
            { kg: "0,5", price: "1.50" },
            { kg: "2.25", price: "2" },
          ],
        },
        "m",
      )?.weight_tiers,
    ).toEqual([
      { up_to_g: 500, price_minor: 150 },
      { up_to_g: 2250, price_minor: 200 },
    ]);
  });
  it("hydrates existing methods without losing translations, tiers or zero values", () => {
    const method = {
      id: "method",
      market_id: "m",
      carrier: "personal_pickup" as const,
      name_i18n: { cs: "Osobní odběr", de: "Abholung" },
      description_i18n: { de: "Beschreibung" },
      price_minor: 125,
      free_over_minor: 0,
      cod_allowed: true,
      cod_fee_minor: 250,
      weight_tiers: [{ up_to_g: 1001, price_minor: 345 }],
      active: false,
      position: -2,
      delivery_days: { from: 0, to: 2 },
      created_at: "2026-09-25T00:00:00Z",
      updated_at: "2026-09-25T00:00:00Z",
    };
    const { id: _id, created_at: _created, updated_at: _updated, ...input } = method;
    expect(shippingInput(shippingForm(method), "m")).toEqual(input);
    expect(cleanTranslations({ cs: "  ", sk: " Dobierka ", de: "Nachnahme" })).toEqual({
      sk: "Dobierka",
      de: "Nachnahme",
    });
  });
  it("takes both delivery days in order, or none", () => {
    const days = (deliveryFrom: string, deliveryTo: string) =>
      shippingInput({ ...valid(), deliveryFrom, deliveryTo }, "m")?.delivery_days;
    expect(days("", " ")).toBeNull();
    expect(days("1", " 3 ")).toEqual({ from: 1, to: 3 });
    for (const [from, to] of [
      ["2", ""],
      ["", "2"],
      ["3", "2"],
      ["1", "61"],
      ["1.5", "2"],
    ] as const)
      expect(days(from, to), `${from}-${to}`).toBeUndefined();
  });
  it("rejects blank names, malformed amounts and non-integer positions", () => {
    expect(shippingInput(shippingForm(), "m")).toBeNull();
    for (const patch of [
      { price: "-1" },
      { freeOver: "x" },
      { position: "" },
      { position: "1.2" },
      { position: "2147483648" },
    ]) {
      expect(shippingInput({ ...valid(), ...patch }, "m")).toBeNull();
    }
  });
  it("reads weights in kilograms", () => {
    expect(kilograms(5000, "cs")).toBe("5\u00a0kg");
    expect(kilograms(500, "cs")).toBe("0,5\u00a0kg");
    expect(kilograms(1001, "en")).toBe("1.001\u00a0kg");
  });
  it("asks about recording only for a counter payment nobody confirmed", () => {
    const on = { ...valid(), carrier: "personal_pickup", cod: true, codFee: "0" } as const;
    const stored = (over: Partial<Schemas["ShippingMethod"]>) =>
      ({
        carrier: "personal_pickup",
        cod_allowed: true,
        active: true,
        ...over,
      }) as Schemas["ShippingMethod"];
    expect(recordingAsk(on)).toBe("required");
    expect(recordingAsk(on, stored({ cod_allowed: false }))).toBe("required");
    expect(recordingAsk(on, stored({}))).toBe("optional");
    expect(
      recordingAsk(on, stored({ counter_recording_confirmed_at: "2026-12-24T10:00:00Z" })),
    ).toBeUndefined();
    for (const other of [{ cod: false }, { active: false }, { carrier: "ppl" as const }])
      expect(recordingAsk({ ...on, ...other })).toBeUndefined();
    expect(shippingInput({ ...on, recorded: true }, "m")?.counter_recording_confirmed).toBe(true);
  });
});
