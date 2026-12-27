import type { Tone } from "@platform/ui";

interface Facts {
  starts_at?: string | null;
  ends_at?: string | null;
  usage_limit?: number | null;
  used_count?: number;
}

export type DiscountState = "scheduled" | "running" | "used_up" | "ended";

export const discountTone: Record<DiscountState, Tone> = {
  scheduled: "info",
  running: "success",
  used_up: "neutral",
  ended: "neutral",
};

export function discountState(d: Facts, now = new Date()): DiscountState {
  if (d.starts_at && new Date(d.starts_at) > now) return "scheduled";
  if (d.ends_at && new Date(d.ends_at) <= now) return "ended";
  return d.usage_limit != null && (d.used_count ?? 0) >= d.usage_limit ? "used_up" : "running";
}

type DiscountWhen =
  | { key: "startsOn" | "endsOn" | "endedOn"; date: string }
  | { key: "endsIn"; days: number }
  | { key: "endsToday" | "noEnd" };

const COUNTDOWN_DAYS = 14;

const calendarDay = (d: Date) => Date.UTC(d.getFullYear(), d.getMonth(), d.getDate());

export function discountWhen(d: Facts, now = new Date()): DiscountWhen | undefined {
  const state = discountState(d, now);
  if (state === "used_up") return undefined;
  if (state === "scheduled" && d.starts_at) return { key: "startsOn", date: d.starts_at };
  if (!d.ends_at) return { key: "noEnd" };
  if (state === "ended") return { key: "endedOn", date: d.ends_at };
  const days = (calendarDay(new Date(d.ends_at)) - calendarDay(now)) / 86_400_000;
  if (days < 1) return { key: "endsToday" };
  return days <= COUNTDOWN_DAYS ? { key: "endsIn", days } : { key: "endsOn", date: d.ends_at };
}
