const UNITS = { minutes: 1, hours: 60, days: 1440 };

export interface TimeToPay {
  count: string;
  unit: keyof typeof UNITS;
}

export function fromMinutes(minutes: number | null | undefined): TimeToPay {
  if (minutes == null) return { count: "", unit: "hours" };
  const unit = minutes % 1440 === 0 ? "days" : minutes % 60 === 0 ? "hours" : "minutes";
  return { count: String(minutes / UNITS[unit]), unit };
}

/** `null` = the method's usual time; `undefined` = not 5 minutes to 30 days. */
export function toMinutes({ count, unit }: TimeToPay): number | null | undefined {
  const n = count.trim();
  if (n === "") return null;
  if (!/^\d{1,5}$/.test(n)) return undefined;
  const minutes = Number(n) * UNITS[unit];
  return minutes >= 5 && minutes <= 43_200 ? minutes : undefined;
}

export const spacedIban = (iban: string) => iban.replace(/(.{4})(?=.)/g, "$1 ");
