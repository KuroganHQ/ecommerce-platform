import type { Page } from "playwright";
import type { HomeText } from "./budget.ts";

export async function missingTexts(page: Page, texts: HomeText[]): Promise<string[]> {
  if (!texts.length) return [];
  const shown = await page.evaluate(() => ({
    page: document.body.innerText,
    links: [...document.querySelectorAll<HTMLElement>("a[href]")]
      .filter((a) => a.checkVisibility())
      .map((a) => a.innerText),
  }));
  const plain = (s: string) => s.replace(/\s+/g, " ").toLowerCase();
  const all = plain(shown.page);
  const links = shown.links.map(plain);
  return texts
    .filter(({ text, button }) =>
      button ? !links.some((l) => l.includes(plain(text))) : !all.includes(plain(text)),
    )
    .map(
      ({ section, text, button }) =>
        `the section ${section} does not show its ${button ? "button" : "text"} "${text}"`,
    );
}
