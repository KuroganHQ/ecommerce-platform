import { ApiError, type Schemas } from "./api.ts";

export interface RefundForm {
  quantities: string[];
  shipping: boolean;
  paymentFee: boolean;
  reason: string;
  iban: string;
}

const refundRefusals = [
  "refund_no_balance",
  "refund_rejected",
  "refund_too_late",
  "refund_disputed",
  "refund_look_there",
  "refund_not_there",
  "refund_part_too_early",
  "refund_sent_just_now",
] as const;

export const refundRefusalOf = (error: unknown) =>
  error instanceof ApiError ? refundRefusals.find((code) => code === error.code) : undefined;

export function needsRefundIban(method: string): boolean {
  return ["bank_transfer", "cod", "tatrapay", "besteron"].includes(method);
}

export function refundInput(
  lines: readonly { id: string; quantity: number }[],
  form: RefundForm,
  requireIban: boolean,
): Schemas["RefundInput"] | null {
  const iban = form.iban.replace(/\s/g, "").toUpperCase();
  if (requireIban && !iban) return null;
  const selected: NonNullable<Schemas["RefundInput"]["lines"]> = [];
  for (const [index, line] of lines.entries()) {
    const value = form.quantities[index] ?? "";
    const quantity = Number(value);
    if (!/^\d+$/.test(value) || !Number.isSafeInteger(quantity) || quantity > line.quantity)
      return null;
    if (quantity === 0) continue;
    selected.push({ order_line_id: line.id, quantity });
  }
  if (!selected.length && !form.shipping && !form.paymentFee) return null;
  return {
    lines: selected,
    shipping: form.shipping,
    payment_fee: form.paymentFee,
    reason: form.reason.trim() || null,
    iban: iban || null,
  };
}

export function safeDownloadUrl(value: string): string | null {
  try {
    const url = new URL(value);
    return url.protocol === "https:" || url.protocol === "http:" ? url.href : null;
  } catch {
    return null;
  }
}

function delay(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    signal.throwIfAborted();
    const abort = () => {
      clearTimeout(timer);
      reject(signal.reason);
    };
    const timer = setTimeout(() => {
      signal.removeEventListener("abort", abort);
      resolve();
    }, ms);
    signal.addEventListener("abort", abort, { once: true });
  });
}

export class DocumentError extends Error {
  readonly code: "document_failed" | "document_timeout";
  readonly detail: string | undefined;
  constructor(code: "document_failed" | "document_timeout", detail?: string) {
    super(detail || code);
    this.code = code;
    this.detail = detail;
  }
}

/** Poll at most 40 times (60s); the caller also aborts network requests on navigation. */
export async function pollDocument<T extends { status: string; error?: string | null }>(
  read: () => Promise<T>,
  signal: AbortSignal,
  wait = delay,
): Promise<T> {
  for (let attempt = 0; attempt < 40; attempt++) {
    signal.throwIfAborted();
    await wait(1500, signal);
    signal.throwIfAborted();
    const document = await read();
    signal.throwIfAborted();
    if (document.status === "ready") return document;
    if (document.status === "failed")
      throw new DocumentError("document_failed", document.error ?? undefined);
  }
  throw new DocumentError("document_timeout");
}
