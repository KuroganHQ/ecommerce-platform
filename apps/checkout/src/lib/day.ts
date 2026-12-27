const format = (locale: string, iso: string, style: Intl.DateTimeFormatOptions) =>
  new Intl.DateTimeFormat(locale, { ...style, timeZone: "Europe/Prague" }).format(new Date(iso));

export const day = (locale: string, iso: string) => format(locale, iso, { dateStyle: "medium" });

export const dayAndTime = (locale: string, iso: string) =>
  format(locale, iso, { dateStyle: "medium", timeStyle: "short" });
