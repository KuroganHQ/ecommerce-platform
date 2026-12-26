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

function rememberIfPossible(payment: string, orderPage: string) {
  const list = [...kept(), [payment, orderPage]].slice(-MOST);
  try {
    localStorage.setItem(KEPT, JSON.stringify(list));
  } catch {
    return;
  }
}

export function leaveToPay(link: string, orderPage: string) {
  const url = new URL(link, location.href);
  const note = new URLSearchParams(url.hash.slice(1)).get("paymentId");
  const payment = note ?? url.searchParams.get("paymentId");
  if (payment) rememberIfPossible(payment, new URL(orderPage, location.href).pathname);
  location.assign(note ? link.slice(0, link.indexOf("#")) : link);
}

export function orderPaidFrom(search: string): string | null {
  const payment = new URLSearchParams(search).get("paymentId");
  return kept().find(([id]) => id === payment)?.[1] ?? null;
}

export const afterNewAttempt = (href: string) => {
  const url = new URL(href);
  return `${url.origin}${url.pathname}`;
};
