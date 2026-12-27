import type { WithdrawalForm as Form } from "@platform/storefront-sdk/types";
import { renderToString } from "solid-js/web";
import { expect, test, vi } from "vitest";
import cs from "../../../../crates/commerce/src/storefront/messages/cs.json";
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
