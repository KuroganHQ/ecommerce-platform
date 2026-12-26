import type { RunPhase } from "./themes.ts";

const WORK = ["reading", "changing", "building", "checking"] as const;
export type WorkStep = (typeof WORK)[number];

export function workSteps(phase: RunPhase): { step: WorkStep; state: "done" | "now" | "next" }[] {
  const order: readonly RunPhase[] = WORK;
  const now = order.indexOf(phase);
  return WORK.map((step, i) => {
    if (i === now) return { step, state: "now" };
    return { step, state: i < now ? "done" : "next" };
  });
}

export type Problem = "quota" | "again" | "checks" | "smaller" | "reword";

const PROBLEMS: Record<string, Problem> = {
  ai_quota_exceeded: "quota",
  repair_limit: "checks",
  checks_failed: "checks",
  unverified: "checks",
  turn_limit: "smaller",
  budget: "smaller",
  timeout: "smaller",
  ai_refused: "reword",
  no_changes: "reword",
};

export const problemOf = (error: string): Problem => PROBLEMS[error.split(":")[0] ?? ""] ?? "again";

export function conversation(
  steps: readonly { run: { id: string; created_at: string } }[],
  direct: readonly { id: string; at: string }[],
): string[] {
  return [
    ...steps.map(({ run }) => ({ key: `run ${run.id}`, at: Date.parse(run.created_at) })),
    ...direct.map(({ id, at }) => ({ key: `direct ${id}`, at: Date.parse(at) })),
  ]
    .sort((a, b) => a.at - b.at)
    .map(({ key }) => key);
}
