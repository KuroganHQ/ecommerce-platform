import { expect, it } from "vitest";
import { addressTyped, guessCountry, suggestedAddress } from "./signup.ts";

it("makes an address from the shop's name", () => {
  expect(suggestedAddress("Dílna u Lípy")).toBe("dilna-u-lipy");
  expect(suggestedAddress("  Žluťoučký kůň & syn, s.r.o. ")).toBe("zlutoucky-kun-syn-s-r-o");
  expect(suggestedAddress("Магазин")).toBe("");
  expect(suggestedAddress(`${"a".repeat(62)} b`)).toBe("a".repeat(62));
});

it("turns what a person types into an address without getting in their way", () => {
  let text = "";
  for (const key of "Můj  obchod 2!") text = addressTyped(text + key);
  expect(text).toBe("muj-obchod-2-");
  expect(addressTyped("-")).toBe("");
});

it("guesses the country from the browser's languages", () => {
  const countries = ["CZ", "SK", "DE", "AT"].map((country) => ({ country }));
  expect(guessCountry(["cs"], countries)).toBe("CZ");
  expect(guessCountry(["de-AT", "de"], countries)).toBe("AT");
  expect(guessCountry(["en-US", "en", "sk"], countries)).toBe("SK");
  expect(guessCountry(["en-US"], countries)).toBe("");
});
