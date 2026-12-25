import type { OrderPayment } from "@platform/storefront-sdk/types";
import { describe, expect, it } from "vitest";
import { paymentName, paymentNote } from "./payment-note.ts";

it("names what the customer used, or the method while that is not known", () => {
  const m = { "payment.stripe": "Online", "payment.blik": "BLIK" };
  expect(paymentName(m, { method: "stripe", paid_with: "blik" })).toBe("BLIK");
  expect(paymentName(m, { method: "stripe", paid_with: "a_new_word" })).toBe("Online");
  expect(paymentName(m, { method: "stripe" })).toBe("Online");
});

describe("payment note", () => {
  it("does not wait for money that already came and partly went back", () => {
    for (const method of ["stripe", "bank_transfer", "cod"] as const) {
      expect(paymentNote({ status: "partially_refunded", method })).toBeNull();
      expect(paymentNote({ status: "refunded", method })).toBeNull();
    }
  });

  it("does not say that the payment is in while a change waits for the difference", () => {
    const change = { id: "c" } as NonNullable<OrderPayment["change"]>;
    const waits = { status: "paid", method: "stripe", change } as const;
    expect(paymentNote(waits)).toBeNull();
    const attempt = { id: "a", status: "failed", created_at: "" } as const;
    expect(paymentNote({ ...waits, attempt })).toBe("order.payment_failed");
  });

  it("says first that we are finding out about the payment once the time to pay is over", () => {
    const over = { method: "stripe", checking_until: "2026-12-26T09:30:00Z" } as const;
    expect(paymentNote({ ...over, status: "unpaid" })).toBe("order.payment_checking");
    expect(paymentNote({ ...over, status: "failed" })).toBe("order.payment_checking");
    const change = { id: "c" } as NonNullable<OrderPayment["change"]>;
    expect(paymentNote({ ...over, status: "paid", change })).toBe("order.payment_checking");
  });

  it("says that a payment is at the bank, and once the money is on its way not to pay again", () => {
    const at = { method: "tatrapay", at_bank: { accepted: false } } as const;
    expect(paymentNote({ ...at, status: "unpaid" })).toBe("order.payment_at_bank");
    const accepted = { ...at, at_bank: { accepted: true } } as const;
    expect(paymentNote({ ...accepted, status: "authorized" })).toBe("order.payment_accepted");
    const change = { id: "c" } as NonNullable<OrderPayment["change"]>;
    expect(paymentNote({ ...at, status: "paid", change })).toBe("order.payment_at_bank");
    const checking_until = "2026-12-26T09:30:00Z";
    expect(paymentNote({ ...at, status: "unpaid", checking_until })).toBe("order.payment_checking");
    expect(paymentNote({ ...accepted, status: "authorized", checking_until })).toBe(
      "order.payment_accepted",
    );
  });

  it("says what an open or finished payment needs", () => {
    expect(paymentNote({ status: "paid", method: "cod" })).toBe("order.payment_paid");
    expect(paymentNote({ status: "unpaid", method: "cod" })).toBe("order.cod_note");
    expect(paymentNote({ status: "expired", method: "stripe" })).toBe("order.payment_expired");
    expect(paymentNote({ status: "failed", method: "stripe" })).toBe("order.payment_failed");
    expect(paymentNote({ status: "unpaid", method: "bank_transfer" })).toBe(
      "order.bank_transfer_note",
    );
    expect(paymentNote({ status: "unpaid", method: "stripe" })).toBe("order.payment_waiting");
  });
});
