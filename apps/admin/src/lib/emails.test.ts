import { expect, it, vi } from "vitest";
import { mailProblem } from "./emails.ts";

vi.hoisted(() =>
  Object.assign(globalThis, {
    document: { documentElement: {} },
    localStorage: { getItem: (key: string) => (key === "admin.locale" ? "en" : null) },
  }),
);

it("says in words that a mailbox does not exist and passes other answers on", () => {
  const plain = "The recipient's mailbox is not available.";
  expect(mailProblem("permanent error (550): 5.1.1 user unknown")).toBe(plain);
  expect(mailProblem("550 5.1.1 mailbox unavailable")).toBe(plain);
  expect(mailProblem("timeout after DATA")).toBe("timeout after DATA");
});
