import { beforeEach, describe, expect, it, vi } from "vitest";

const stored = new Map<string, string>();

async function openAdmin(language: string) {
  stored.clear();
  stored.set("admin.locale", language);
  vi.resetModules();
  return import("./index.ts");
}

beforeEach(() => {
  vi.doUnmock("./en.ts");
  vi.stubGlobal("document", { documentElement: {} });
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => stored.get(key) ?? null,
    setItem: (key: string, value: string) => stored.set(key, value),
  });
});

describe("the admin language", () => {
  it("has the texts of the stored language as soon as the module is there", async () => {
    const { t, locale } = await openAdmin("sk");
    expect([locale(), t("common.close")]).toEqual(["sk", "Zavrieť"]);
  });

  it("keeps the old texts until the new ones are there, then changes both together", async () => {
    const { t, locale, setLocale } = await openAdmin("sk");
    const switched = setLocale("cs");
    expect([locale(), t("common.close")]).toEqual(["sk", "Zavrieť"]);
    await switched;
    expect([locale(), t("common.close")]).toEqual(["cs", "Zavřít"]);
    expect(stored.get("admin.locale")).toBe("cs");
  });

  it("ends on the last language chosen, whichever download finishes last", async () => {
    const { t, locale, setLocale } = await openAdmin("sk");
    await Promise.all([setLocale("cs"), setLocale("sk")]);
    expect([locale(), t("common.close")]).toEqual(["sk", "Zavrieť"]);
  });

  it("stays in the current language and says so when the download fails", async () => {
    const { t, locale, setLocale, onLocaleFailure } = await openAdmin("sk");
    const failed = vi.fn();
    onLocaleFailure(failed);
    vi.doMock("./en.ts", () => {
      throw new TypeError("Failed to fetch dynamically imported module");
    });
    await setLocale("en");
    expect([locale(), t("common.close")]).toEqual(["sk", "Zavrieť"]);
    expect(stored.get("admin.locale")).toBe("sk");
    expect(failed).toHaveBeenCalledOnce();
  });
});

describe("the time of something recent", () => {
  const now = new Date(2026, 11, 28, 0, 30);
  const said = async (language: string, at: Date) =>
    (await openAdmin(language)).formatRecent(at.toISOString(), now);

  it("names today and yesterday by the calendar, not by hours", async () => {
    expect(await said("cs", new Date(2026, 11, 28, 0, 5))).toBe("Dnes 0:05");
    expect(await said("cs", new Date(2026, 11, 27, 23, 55))).toBe("Včera 23:55");
    expect(await said("en", new Date(2026, 11, 27, 9, 0))).toMatch(/^Yesterday 9:00\sAM$/);
  });

  it("says the day before that, and the year only when it is another one", async () => {
    expect(await said("cs", new Date(2026, 11, 26, 16, 51))).toBe("26. 12. 16:51");
    expect(await said("cs", new Date(2025, 11, 26, 16, 51))).toBe("26. 12. 2025 16:51");
  });

  it("never calls a time that is still to come today", async () => {
    expect(await said("cs", new Date(2026, 11, 29, 8, 0))).toBe("29. 12. 8:00");
  });
});
