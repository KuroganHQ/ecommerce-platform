import { describe, expect, it } from "vitest";
import { paymentNote } from "./payment-note.ts";

describe("payment note", () => {
  it("does not wait for money that already came and partly went back", () => {
    for (const method of ["stripe", "bank_transfer", "cod"] as const) {
      expect(paymentNote({ status: "partially_refunded", method })).toBeNull();
      expect(paymentNote({ status: "refunded", method })).toBeNull();
    }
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
