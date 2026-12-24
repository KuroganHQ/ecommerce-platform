const UNITS = { minutes: 1, hours: 60, days: 1440 };

export interface TimeToPay {
  count: string;
  unit: keyof typeof UNITS;
}

export function fromMinutes(minutes: number): TimeToPay {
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

/** `undefined` = not a whole number from 0 to 10000. */
export function toPosition(value: string): number | undefined {
  const n = value.trim();
  return /^\d{1,5}$/.test(n) && Number(n) <= 10_000 ? Number(n) : undefined;
}

export const spacedIban = (iban: string) => iban.replace(/(.{4})(?=.)/g, "$1 ");

interface OfferedMethod {
  kind: string;
  offered: boolean;
  test: boolean;
  /** False when what decides `offered` or `test` could not be loaded. */
  sure: boolean;
}

export function leftWithout(
  kind: string,
  methods: readonly OfferedMethod[],
): "nothing" | "test" | "unknown" | undefined {
  const going = methods.find((m) => m.kind === kind);
  const left = methods.filter((m) => m.kind !== kind && m.offered);
  if (!going?.offered || left.some((m) => m.sure && !m.test)) return undefined;
  if (left.some((m) => !m.sure)) return "unknown";
  if (left.length === 0) return "nothing";
  return going.test ? undefined : "test";
}
