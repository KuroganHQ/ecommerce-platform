import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { autosave, type SaveState } from "./autosave.ts";

const WAIT = 800;

function setup() {
  const sent: string[] = [];
  const answers: ((error?: unknown) => void)[] = [];
  const shown: SaveState["at"][] = [];
  const saver = autosave<string>({
    save: (text) => {
      sent.push(text);
      return new Promise((resolve, reject) => {
        answers.push((error) => (error ? reject(error) : resolve()));
      });
    },
    stops: (error) => error === "somebody else",
    show: (state) => shown.push(state.at),
    wait: WAIT,
  });
  const answer = async (error?: unknown) => {
    answers.shift()?.(error);
    await vi.advanceTimersByTimeAsync(0);
  };
  return { saver, sent, shown, answer, pause: () => vi.advanceTimersByTimeAsync(WAIT) };
}

describe("saving by itself", () => {
  beforeEach(() => void vi.useFakeTimers());
  afterEach(() => void vi.useRealTimers());

  it("saves once the typing pauses and says saved only when the server has it", async () => {
    const { saver, sent, shown, answer, pause } = setup();
    saver.change("Z");
    saver.change("Zima");
    expect(sent).toEqual([]);
    await pause();
    expect(sent).toEqual(["Zima"]);
    expect(shown.at(-1)).toBe("saving");
    await answer();
    expect(shown.at(-1)).toBe("saved");
    expect(saver.dirty()).toBe(false);
  });

  it("sends what was typed during a save after it, never beside it", async () => {
    const { saver, sent, shown, answer, pause } = setup();
    saver.change("Zima");
    await pause();
    saver.change("Zima v");
    saver.change("Zima v horách");
    await pause();
    expect(sent).toEqual(["Zima"]);
    await answer();
    expect(shown.at(-1)).toBe("waiting");
    expect(saver.dirty()).toBe(true);
    await pause();
    expect(sent).toEqual(["Zima", "Zima v horách"]);
    await answer();
    expect(shown.at(-1)).toBe("saved");
  });

  it("keeps a refused text, does not repeat it, and goes on with the next change", async () => {
    const { saver, sent, shown, answer, pause } = setup();
    saver.change("half");
    await pause();
    await answer("a field is missing");
    expect(shown.at(-1)).toBe("refused");
    expect(saver.dirty()).toBe(true);
    await pause();
    expect(sent).toEqual(["half"]);
    saver.change("whole");
    await pause();
    await answer();
    expect(sent).toEqual(["half", "whole"]);
    expect(shown.at(-1)).toBe("saved");
  });

  it("goes on by itself when the text changed while the old one was refused", async () => {
    const { saver, sent, answer, pause } = setup();
    saver.change("half");
    await pause();
    saver.change("whole");
    await answer("a field is missing");
    await pause();
    expect(sent).toEqual(["half", "whole"]);
  });

  it("sends nothing more once somebody else changed the page, until the person decides", async () => {
    const { saver, sent, shown, answer, pause } = setup();
    saver.change("mine");
    await pause();
    await answer("somebody else");
    saver.change("mine, longer");
    await pause();
    expect(sent).toEqual(["mine"]);
    expect(shown.at(-1)).toBe("refused");
    expect(await saver.afterSaving(async () => "published")).toBeUndefined();

    saver.change("mine, longer");
    saver.goOn();
    await pause();
    expect(sent).toEqual(["mine", "mine, longer"]);
  });

  it("publishes only what is saved and holds the next save until it is live", async () => {
    const { saver, sent, answer, pause } = setup();
    saver.change("Zima");
    let live: () => void = () => {};
    const publish = vi.fn(() => new Promise<string>((done) => (live = () => done("live"))));
    const published = saver.afterSaving(publish);
    await vi.advanceTimersByTimeAsync(0);
    expect(sent, "no need to wait for the pause").toEqual(["Zima"]);
    expect(publish).not.toHaveBeenCalled();
    await answer();
    expect(publish).toHaveBeenCalledOnce();

    saver.change("Jaro");
    await pause();
    expect(sent).toEqual(["Zima"]);
    live();
    expect(await published).toBe("live");
    await pause();
    expect(sent).toEqual(["Zima", "Jaro"]);
  });

  it("does not publish a refused page", async () => {
    const { saver, answer } = setup();
    saver.change("half");
    const publish = vi.fn(async () => "live");
    const published = saver.afterSaving(publish);
    await vi.advanceTimersByTimeAsync(0);
    await answer("a field is missing");
    expect(await published).toBeUndefined();
    expect(publish).not.toHaveBeenCalled();
  });

  it("drops the unsaved changes when the draft is discarded", async () => {
    const { saver, sent, shown, answer, pause } = setup();
    saver.change("half");
    await pause();
    await answer("a field is missing");
    expect(await saver.discardingUnsaved(async () => "gone")).toBe("gone");
    await pause();
    expect(sent).toEqual(["half"]);
    expect(saver.dirty()).toBe(false);
    expect(shown.at(-1)).toBe("saved");
  });
});
