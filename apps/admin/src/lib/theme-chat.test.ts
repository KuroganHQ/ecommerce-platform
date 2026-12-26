import { describe, expect, it } from "vitest";
import { conversation, problemOf, workSteps } from "./theme-chat.ts";

describe("what AI is doing now", () => {
  it("has four steps, and one of them is now", () => {
    expect(workSteps("building").map((s) => s.state)).toEqual(["done", "done", "now", "next"]);
    expect(workSteps("reading").map((s) => s.step)).toEqual([
      "reading",
      "changing",
      "building",
      "checking",
    ]);
  });

  it("has not started while the request waits for its turn", () => {
    expect(workSteps("waiting").every((s) => s.state === "next")).toBe(true);
  });
});

describe("a problem has one next step", () => {
  it.each([
    ["ai_quota_exceeded: the monthly allowance", "quota"],
    ["ai_unavailable: 529", "again"],
    ["interrupted: the worker stopped", "again"],
    ["repair_limit: the checks still failed", "checks"],
    ["unverified: axe", "checks"],
    ["turn_limit: the agent used all 25 turns", "smaller"],
    ["ai_refused: the model declined", "reword"],
    ["no_changes: the agent changed nothing", "reword"],
    ["something new", "again"],
  ])("%s", (error, problem) => {
    expect(problemOf(error)).toBe(problem);
  });
});

describe("the conversation", () => {
  it("puts wishes with and without an AI edit in the order they were said", () => {
    const run = (id: string, created_at: string) => ({ run: { id, created_at } });
    expect(
      conversation(
        [run("a", "2026-12-26T10:00:00Z"), run("b", "2026-12-26T10:09:00Z")],
        [{ id: "c", at: "2026-12-26T10:05:00.120Z" }],
      ),
    ).toEqual(["run a", "direct c", "run b"]);
  });
});
