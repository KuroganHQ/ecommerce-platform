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

/** What a component leaves out, inside the element that `data-component` marks as its own. */
export async function missingSettings(page: Page, components: ComponentTexts[]): Promise<string[]> {
  if (!components.length) return [];
  const shown = await page.evaluate(() =>
    [...document.querySelectorAll<HTMLElement>("main [data-component]")].map((el) => {
      const inside = [...el.querySelectorAll<HTMLElement>("*")];
      const attributes = inside.flatMap((x) =>
        ["href", "alt", "aria-label", "title"].map((name) => x.getAttribute(name)),
      );
      const pictures = inside.filter((x) => x.matches("img, svg, video, canvas, input, iframe"));
      return {
        key: el.dataset.component,
        something: el.innerText.trim() !== "" || pictures.some((x) => x.checkVisibility()),
        texts: [el.textContent, ...attributes].join(" "),
        links: inside
          .filter((x) => x.matches("a[href]") && x.checkVisibility())
          .map((a) => a.innerText)
          .join(" "),
      };
    }),
  );
  const plain = (s: string) => s.replace(/\s+/g, "").toLowerCase();
  const lost = (wanted: Record<string, string>, there: string) => {
    const places = Object.entries(wanted).filter(([, text]) => !plain(there).includes(plain(text)));
    return [...new Set(places.map(([place]) => place.replace(/\.\d+/g, "")))].join(", ");
  };
  return components.flatMap(({ component, texts, buttons }) => {
    const own = shown.find((s) => s.key === component);
    if (!own?.something) return [`the component ${component} does not show`];
    const settings = lost(texts, own.texts);
    const links = lost(buttons, own.links);
    return [
      ...(settings ? [`the component ${component} does not show ${settings}`] : []),
      ...(links ? [`the component ${component} does not show ${links} as a link`] : []),
    ];
  });
}
