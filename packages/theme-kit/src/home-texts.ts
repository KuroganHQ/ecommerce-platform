import type { Page } from "playwright";
import type { ComponentTexts, HomeText } from "./budget.ts";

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

/** The settings of components that a page leaves out: not in a text, nor in a description or address. */
export async function missingSettings(page: Page, components: ComponentTexts[]): Promise<string[]> {
  if (!components.length) return [];
  const shown = await page.evaluate(() =>
    [
      document.body.textContent,
      ...[...document.querySelectorAll("main *")].flatMap((el) =>
        ["href", "alt", "aria-label", "title"].map((name) => el.getAttribute(name)),
      ),
    ].join(" "),
  );
  const all = shown.replace(/\s+/g, "");
  return components.flatMap(({ component, texts }) => {
    const lost = Object.entries(texts).filter(
      ([, text]) => !all.includes(text.replace(/\s+/g, "")),
    );
    if (lost.length === 0) return [];
    if (lost.length === Object.keys(texts).length)
      return [`the component ${component} does not show`];
    const places = lost.map(([place]) => place.replace(/\.\d+/g, ""));
    return [`the component ${component} does not show ${[...new Set(places)].join(", ")}`];
  });
}
