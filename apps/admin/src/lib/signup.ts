import { createAdminClient } from "@platform/admin-client";
import { aiUsage, whyWithoutAi } from "./ai.ts";
import { type Schemas, unwrap } from "./api.ts";
import { API_ORIGIN } from "./config.ts";
import { slugify } from "./product-form.ts";

const publicApi = createAdminClient({ baseUrl: API_ORIGIN });

/** What a new shop can choose from; `undefined` when sign-up is off. */
export async function signupStatus() {
  return (await publicApi.GET("/signup")).data;
}

export function requestSignup(email: string) {
  return unwrap(publicApi.POST("/signup", { body: { email } }));
}

type MovingFrom = Schemas["MovingFrom"];
export type Answer = MovingFrom | "no";

/** The page that brings a shop over from each place. */
export const MOVE_PAGE: Record<MovingFrom, string> = {
  shopify: "/imports",
  shoptet: "/imports",
  woocommerce: "/imports",
  other: "/imports",
};
export const MOVES = Object.keys(MOVE_PAGE) as MovingFrom[];

const MAX_ADDRESS = 63;

/** The text of the address field: a hyphen at the end stays, another word may follow. */
export function addressTyped(text: string): string {
  const rest = /[^\p{L}\p{M}\p{N}]$/u.test(text) ? "-" : "";
  const address = slugify(text);
  return (address && address + rest).slice(0, MAX_ADDRESS);
}

export function suggestedAddress(name: string): string {
  return slugify(name).slice(0, MAX_ADDRESS).replace(/-+$/, "");
}

export function guessCountry(
  languages: readonly string[],
  countries: readonly { country: string }[],
): string {
  for (const tag of languages) {
    const { region } = new Intl.Locale(tag).maximize();
    if (countries.some((c) => c.country === region)) return region ?? "";
  }
  return "";
}

/** Where a person goes right after creating a shop. */
export async function firstPage(answer: Answer): Promise<string> {
  if (answer !== "no") return MOVE_PAGE[answer];
  const usage = await aiUsage().catch(() => undefined);
  return usage && !whyWithoutAi(usage) ? "/start" : "/";
}
