import renderer from "@astrojs/solid-js/server.js";
import { experimental_AstroContainer as AstroContainer } from "astro/container";
import { describe, expect, test } from "vitest";
import cs from "../../../../crates/commerce/src/storefront/messages/cs.json";
import en from "../../../../crates/commerce/src/storefront/messages/en.json";
import sk from "../../../../crates/commerce/src/storefront/messages/sk.json";
import type { AddressValues, Problem } from "../lib/checkout-steps";
import AddressesForm from "./AddressesForm.astro";

const EMPTY = { name: " ", company: null, street: "", city: "", postal_code: "", country: "SK" };
const REFUSED: Problem = { step: "addresses", field: null, message: "address.invalid" };

async function shown(
  m: Record<string, string>,
  values: Partial<AddressValues> = {},
  problem: Problem | null = REFUSED,
) {
  const container = await AstroContainer.create();
  container.addServerRenderer({ name: "@astrojs/solid-js", renderer });
  const company = { buying: false, registration: "", tax: "", vat: "" };
  return container.renderToString(AddressesForm, {
    props: {
      m,
      locale: "sk",
      countries: ["SK"],
      pageToken: "t",
      values: { billing: EMPTY, shipping: EMPTY, elsewhere: true, company, ...values },
      problem,
      canCancel: false,
    },
  });
}

function saidAt(html: string, name: string): string | undefined {
  const input = html.match(new RegExp(`<input[^>]*name="${name}"[^>]*>`))?.[0] ?? "";
  if (!input.includes('aria-invalid="true"')) return undefined;
  const id = input.match(/aria-describedby="([^"]*)"/)?.[1];
  return html.match(new RegExp(`<p id="${id}"[^>]*>([^<]*)</p>`))?.[1]?.trim();
}

describe("an empty required field says what to fill in", () => {
  test.each([
    ["sk", sk, "Vyplňte meno a priezvisko.", "Vyplňte ulicu a číslo domu.", "Vyplňte mesto."],
    ["cs", cs, "Vyplňte jméno a příjmení.", "Vyplňte ulici a číslo domu.", "Vyplňte město."],
    ["en", en, "Enter the full name.", "Enter the street and number.", "Enter the city."],
  ])("%s", async (_, m, name, street, city) => {
    const html = await shown(m);
    for (const group of ["billing", "shipping"]) {
      expect(saidAt(html, `${group}_name`)).toBe(name);
      expect(saidAt(html, `${group}_street`)).toBe(street);
      expect(saidAt(html, `${group}_postal_code`)).toBe(m["address.postal_code_missing"]);
      expect(saidAt(html, `${group}_city`)).toBe(city);
      expect(saidAt(html, `${group}_company`)).toBeUndefined();
    }
  });
});

test("a filled field and a form without a refusal say nothing", async () => {
  const billing = { ...EMPTY, name: "Ján Novák", street: "Hlavná 1", city: "Bratislava" };
  const html = await shown(sk, { billing });
  expect(saidAt(html, "billing_name")).toBeUndefined();
  expect(saidAt(html, "billing_postal_code")).toBe("Vyplňte PSČ.");
  expect(saidAt(await shown(sk, {}, null), "billing_name")).toBeUndefined();
});
