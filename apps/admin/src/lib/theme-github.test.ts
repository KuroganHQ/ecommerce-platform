import { expect, test } from "vitest";
import { pollEvery, stateOf } from "./theme-github.ts";

test("a reading hides an older problem, and what heals by itself is not broken", () => {
  expect(stateOf({ syncing: true, problem: "bad_files" })).toBe("reading");
  expect(stateOf({ syncing: false, problem: null })).toBe("connected");
  for (const problem of ["waiting", "busy", "unreachable"] as const)
    expect(stateOf({ syncing: false, problem })).toBe("later");
  for (const problem of [
    "bad_files",
    "no_access",
    "no_branch",
    "platform_key",
    "protected_branch",
    "refused",
  ] as const)
    expect(stateOf({ syncing: false, problem })).toBe("broken");
});

test("the page looks again only when a repository is connected", () => {
  expect(pollEvery(null)).toBe(false);
});
