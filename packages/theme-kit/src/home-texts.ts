import type { Page } from "playwright";
import type { HomeText } from "./budget.ts";

export async function missingTexts(page: Page, texts: HomeText[]): Promise<string[]> {
  if (!texts.length) return [];
  const shown = await page.evaluate(() => ({
    page: document.body.innerText,
    links: [...document.querySelectorAll<HTMLElement>("a[href]")]
      .filter((a) => a.checkVisibility())
      .map((a) => ({ text: a.innerText, href: a.getAttribute("href") ?? "" })),
  }));
  const plain = (s: string) => s.replace(/\s+/g, "").toLowerCase();
  const all = plain(shown.page);
  const has: Record<HomeText["part"], (text: string) => boolean> = {
    heading: (text) => all.includes(plain(text)),
    text: (text) => all.includes(plain(text)),
    button: (text) => shown.links.some((a) => plain(a.text).includes(plain(text))),
    links: (text) => shown.links.some((a) => a.href.includes(text)),
  };
  const missing = texts.filter(({ part, text }) => !has[part](text));
  return [...new Set(missing.map((m) => `the ${m.section} section does not show its ${m.part}`))];
}
