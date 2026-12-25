export const returnedFromProvider = (search: string) => {
  const query = new URLSearchParams(search);
  const status = query.get("redirect_status");
  return (status !== null && status !== "failed") || query.get("returned") === "1";
};

export const afterNewAttempt = (href: string) => {
  const url = new URL(href);
  return `${url.origin}${url.pathname}`;
};
