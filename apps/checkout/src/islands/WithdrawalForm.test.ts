import type { WithdrawalForm as Form } from "@platform/storefront-sdk/types";
import { renderToString } from "solid-js/web";
import { expect, test, vi } from "vitest";
import cs from "../../../../crates/commerce/src/storefront/messages/cs.json";
import en from "../../../../crates/commerce/src/storefront/messages/en.json";
import sk from "../../../../crates/commerce/src/storefront/messages/sk.json";
import WithdrawalForm from "./WithdrawalForm";

const FORM: Form = {
  order_number: "1001",
  placed_at: "2025-12-08T11:00:00Z",
  delivered_at: "2025-12-10T11:00:00Z",
  deadline: "2025-12-24T22:59:59.999Z",
  past_deadline: false,
  eligible: true,
  needs_iban: false,
  lines: [],
  withdrawals: [],
};

const shown = (past_deadline: boolean) =>
  renderToString(() =>
    WithdrawalForm({
      form: { ...FORM, past_deadline },
      target: { mode: "grant" },
      m: cs,
      locale: "cs",
    }),
  );

test("the last day is whole and the shop's API says when the period is over", () => {
  vi.stubEnv("TZ", "UTC");
  expect(shown(false)).toContain("24. 12. 2025 23:59");
  expect(shown(false)).not.toContain(cs["withdraw.past_deadline"]);
  expect(shown(true)).toContain(cs["withdraw.past_deadline"]);
  vi.unstubAllEnvs();
});

test("a shop that takes goods back for longer says so instead of the usual end", () => {
  for (const [locale, m, text] of [
    ["cs", cs, "obchod ale přijímá zboží zpět do 60 dnů od převzetí. Formulář můžete odeslat."],
    ["sk", sk, "obchod však prijíma tovar späť do 60 dní od prevzatia. Formulár môžete odoslať."],
    ["en", en, "the shop takes goods back within 60 days of receipt. You can send the form."],
  ] as const) {
    const html = renderToString(() =>
      WithdrawalForm({
        form: { ...FORM, past_deadline: true, offered_days: 60 },
        target: { mode: "grant" },
        m,
        locale,
      }),
    );
    expect(html).toContain(text);
    expect(html).not.toContain(m["withdraw.past_deadline"]);
  }
});
