import { t } from "@platform/storefront-sdk/format";
import type {
  CheckoutAddress,
  CheckoutView,
  Company,
  PlaceOrderInput,
} from "@platform/storefront-sdk/types";

const DIGITS_ONLY: ReadonlySet<string> = new Set(["CZ", "SK"]);

export const numberKeypad = (countries: readonly string[]): "numeric" | undefined =>
  countries.every((country) => DIGITS_ONLY.has(country)) ? "numeric" : undefined;

export type DetailsStep = "contact" | "addresses";

const STEPS: readonly DetailsStep[] = ["contact", "addresses"];

export type CompanyField = "company_registration" | "company_tax" | "company_vat";

export interface Problem {
  readonly step: DetailsStep | null;
  readonly field: "email" | "phone" | CompanyField | null;
  readonly message: string;
}

const PROBLEMS: Record<string, Problem> = {
  invalid_email: { step: "contact", field: "email", message: "account.invalid_email" },
  invalid_phone: { step: "contact", field: "phone", message: "address.invalid" },
  phone_required: { step: "contact", field: "phone", message: "checkout.phone_required" },
  phone_not_polish: { step: "contact", field: "phone", message: "checkout.phone_not_polish" },
  invalid_address: { step: "addresses", field: null, message: "address.invalid" },
  company_name_required: {
    step: "addresses",
    field: null,
    message: "checkout.company_name_required",
  },
  invalid_registration_number: {
    step: "addresses",
    field: "company_registration",
    message: "checkout.company_registration_invalid",
  },
  invalid_tax_number: {
    step: "addresses",
    field: "company_tax",
    message: "checkout.company_tax_invalid",
  },
  invalid_vat_number: {
    step: "addresses",
    field: "company_vat",
    message: "checkout.company_vat_invalid",
  },
  ship_to_not_allowed: { step: "addresses", field: null, message: "checkout.ship_to_not_allowed" },
  stale_page: { step: null, field: null, message: "checkout.stale_page" },
  identify_failed: { step: null, field: null, message: "checkout.identify_failed" },
  placement_failed: { step: null, field: null, message: "checkout.placement_failed" },
};
const FAILED: Problem = { step: null, field: null, message: "checkout.details_failed" };

export const phoneProblem = (view: CheckoutView): "phone_required" | "phone_not_polish" | null => {
  if (!view.missing.includes("phone")) return null;
  return view.phone ? "phone_not_polish" : "phone_required";
};

export interface ContactValues {
  email: string;
  phone: string;
}
export interface AddressValues {
  billing: CheckoutAddress;
  shipping: CheckoutAddress;
  elsewhere: boolean;
  company: CompanyValues;
}

const REQUIRED = ["name", "street", "postal_code", "city"] as const;
export type RequiredField = (typeof REQUIRED)[number];

export const missingFields = (a: CheckoutAddress): readonly RequiredField[] =>
  REQUIRED.filter((field) => !a[field].trim());

export interface CompanyValues {
  buying: boolean;
  registration: string;
  tax: string;
  vat: string;
}

export const companyValues = (company: Company | null | undefined): CompanyValues => ({
  buying: company != null,
  registration: company?.registration_number ?? "",
  tax: company?.tax_number ?? "",
  vat: company?.vat_number ?? "",
});

export const companyInput = (c: CompanyValues, country: string) =>
  c.buying
    ? {
        registration_number: c.registration,
        tax_number: country === "SK" ? c.tax : null,
        vat_number: c.vat,
      }
    : null;

export function companyLine(c: Company, m: Record<string, string>): string {
  const vat =
    c.country === "SK"
      ? "checkout.company_ic_dph"
      : c.country === "CZ"
        ? "checkout.company_dic"
        : "checkout.company_vat_id";
  return [
    ["checkout.company_registration", c.registration_number],
    ["checkout.company_dic", c.tax_number],
    [vat, c.vat_number],
  ]
    .flatMap(([label, value]) => (label && value ? [`${t(m, label)} ${value}`] : []))
    .join(", ");
}

const VAT_NOTES: ReadonlySet<string> = new Set([
  "vat_number_confirmed",
  "vies_unavailable",
  "delivery_country_unconfirmed",
  "vat_number_invalid",
]);

export const vatNote = (view: CheckoutView): string | null =>
  VAT_NOTES.has(view.vat_decision.reason) ? `checkout.${view.vat_decision.reason}` : null;

export const vatLabel = (
  m: Record<string, string>,
  decision: CheckoutView["vat_decision"] | null | undefined,
  rate: string,
): string =>
  decision?.treatment === "intra_eu_exempt"
    ? t(m, "checkout.vat_exempt")
    : t(m, "checkout.vat", { rate });

export interface ReviewChoices {
  readonly acceptTerms: boolean;
  readonly acceptWithdrawal: boolean;
  readonly emailMarketing: boolean;
  readonly reviewInvites: boolean;
  readonly heurekaRefused: boolean;
  readonly notes: string;
}

export const placementBody = (
  now: CheckoutView,
  shownAtPress: CheckoutView,
  choices: ReviewChoices,
): PlaceOrderInput => ({
  version: now.cart.version,
  total_minor: now.totals.total.amount_minor,
  accept_terms: choices.acceptTerms,
  accept_withdrawal: choices.acceptWithdrawal,
  email_marketing: choices.emailMarketing,
  review_invites: !shownAtPress.heureka && choices.reviewInvites,
  heureka_refused: shownAtPress.heureka ? choices.heurekaRefused : null,
  notes: choices.notes.trim() || null,
});

export type CheckoutPage =
  | { kind: "contact"; values: ContactValues; problem: Problem | null; canCancel: boolean }
  | { kind: "addresses"; values: AddressValues; problem: Problem | null; canCancel: boolean }
  | {
      kind: "review";
      problem: Problem | null;
      choices: ReviewChoices | null;
      refusal: string | null;
    };

const blank = (country: string): CheckoutAddress => ({
  name: "",
  company: null,
  street: "",
  city: "",
  postal_code: "",
  country,
  phone: null,
});

const drafted = (draft: FormData, prefix: "billing" | "shipping"): CheckoutAddress => {
  const field = (suffix: string) => String(draft.get(`${prefix}_${suffix}`) ?? "");
  return {
    name: field("name"),
    company: field("company"),
    street: field("street"),
    postal_code: field("postal_code"),
    city: field("city"),
    country: field("country"),
  };
};

const choices = (draft: FormData): ReviewChoices => {
  const ticked = (name: string) => draft.get(name) === "1";
  return {
    acceptTerms: ticked("accept_terms"),
    acceptWithdrawal: ticked("accept_withdrawal"),
    emailMarketing: ticked("email_marketing"),
    reviewInvites: ticked("review_invites"),
    heurekaRefused: ticked("heureka_refused"),
    notes: String(draft.get("notes") ?? ""),
  };
};

const saved: Record<DetailsStep, (view: CheckoutView) => boolean> = {
  contact: (view) => Boolean(view.email),
  addresses: (view) => view.billing_address != null,
};

function openStep(view: CheckoutView, edit: DetailsStep | undefined, drafted: boolean) {
  if (drafted && edit) return edit;
  if (!saved.contact(view)) return "contact";
  if (edit) return edit;
  return saved.addresses(view) ? null : "addresses";
}

export function checkoutPage(view: CheckoutView, url: URL, submitted?: FormData): CheckoutPage {
  const edit = STEPS.find((s) => s === url.searchParams.get("edit"));
  const draft = edit ? submitted : undefined;
  const open = openStep(view, edit, draft !== undefined);
  const code = url.searchParams.get("error");
  if (open === null && submitted && !edit)
    return { kind: "review", problem: null, choices: choices(submitted), refusal: code };
  const known = code === null ? null : (Object.hasOwn(PROBLEMS, code) && PROBLEMS[code]) || FAILED;
  const problem: Problem | null =
    known && known.step !== open ? { step: null, field: null, message: known.message } : known;
  if (open === null) return { kind: "review", problem, choices: null, refusal: null };
  const canCancel = saved[open](view);
  if (open === "contact")
    return {
      kind: "contact",
      values: draft
        ? { email: String(draft.get("email") ?? ""), phone: String(draft.get("phone") ?? "") }
        : { email: view.email ?? "", phone: view.phone ?? "" },
      problem,
      canCancel,
    };
  const first = view.ship_to_countries[0] ?? "CZ";
  return {
    kind: "addresses",
    values: draft
      ? {
          billing: drafted(draft, "billing"),
          shipping: drafted(draft, "shipping"),
          elsewhere: draft.get("ship_elsewhere") === "1",
          company: {
            buying: draft.get("buying_for_company") === "1",
            registration: String(draft.get("company_registration") ?? ""),
            tax: String(draft.get("company_tax") ?? ""),
            vat: String(draft.get("company_vat") ?? ""),
          },
        }
      : {
          billing: view.billing_address ?? blank(first),
          shipping: view.shipping_address ?? blank(first),
          elsewhere: view.shipping_address != null,
          company: companyValues(view.company),
        },
    problem,
    canCancel,
  };
}

export function regionName(locale: string): (code: string) => string {
  let names: Intl.DisplayNames;
  try {
    names = new Intl.DisplayNames([locale], { type: "region" });
  } catch {
    return (code) => code;
  }
  return (code) => {
    try {
      return names.of(code) ?? code;
    } catch {
      return code;
    }
  };
}

export function addressLine(a: CheckoutAddress, region: (code: string) => string): string {
  return [a.name, a.company, a.street, `${a.postal_code} ${a.city}`, region(a.country)]
    .filter(Boolean)
    .join(", ");
}

export interface ReviewFacts {
  readonly method: string | null;
  readonly destination: {
    readonly label: "checkout.pickup_selected" | "checkout.delivery_address";
    readonly line: string;
  } | null;
  readonly payment: string | null;
  readonly email: string | null;
}

export function reviewFacts(view: CheckoutView, region: (code: string) => string): ReviewFacts {
  const method = view.shipping_methods.find((s) => s.id === view.shipping_method_id) ?? null;
  const point = view.pickup_point;
  const address = view.shipping_address ?? view.billing_address;
  const destination = method?.needs_pickup_point
    ? point
      ? {
          label: "checkout.pickup_selected" as const,
          line: `${point.name}, ${point.street}, ${point.zip} ${point.city}`,
        }
      : null
    : address
      ? { label: "checkout.delivery_address" as const, line: addressLine(address, region) }
      : null;
  return {
    method: method?.name ?? null,
    destination,
    payment: view.payment_methods.find((p) => p.kind === view.payment_method)?.name ?? null,
    email: view.email ?? null,
  };
}
