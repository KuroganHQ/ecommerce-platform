export const afterNewAttempt = (href: string) => {
  const url = new URL(href);
  return `${url.origin}${url.pathname}`;
};
