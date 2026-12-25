const KEPT = "checkout:payments";
const MOST = 20;

type Kept = [payment: string, orderPage: string][];

function kept(): Kept {
  try {
    const list: unknown = JSON.parse(localStorage.getItem(KEPT) ?? "[]");
    return Array.isArray(list) ? (list as Kept) : [];
  } catch {
    return [];
  }
}

/** The bank sends the customer back with the payment only: this browser knows which order it is. */
export function leaveToPay(link: string, orderPage: string) {
  const payment = new URL(link, location.href).searchParams.get("paymentId");
  if (payment) {
    const list = [...kept(), [payment, new URL(orderPage, location.href).pathname]].slice(-MOST);
    try {
      localStorage.setItem(KEPT, JSON.stringify(list));
    } catch {
      // Storage unavailable: the return page points to the link in the e-mail.
    }
  }
  location.assign(link);
}

export function orderPaidFrom(search: string): string | null {
  const payment = new URLSearchParams(search).get("paymentId");
  return kept().find(([id]) => id === payment)?.[1] ?? null;
}

export const afterNewAttempt = (href: string) => {
  const url = new URL(href);
  return `${url.origin}${url.pathname}`;
};
