import { expect, it, vi } from "vitest";
import messages from "../../../../crates/commerce/src/notifications/messages/en.json?raw";
import { emailName, mailProblem, TEMPLATES } from "./emails.ts";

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

it("has a name for every email the server sends", () => {
  const sent = Object.keys(JSON.parse(messages))
    .filter((key) => key.endsWith(".subject"))
    .map((key) => key.slice(0, -".subject".length));
  expect(sent.length).toBeGreaterThan(20);
  expect(sent.filter((name) => !TEMPLATES.some((known) => known === name))).toEqual([]);
  expect(emailName("order_changed")).toBe("Order changed");
});
