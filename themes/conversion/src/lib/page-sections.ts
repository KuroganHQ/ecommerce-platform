import type { HomeSection } from "@platform/storefront-sdk/types";
import { largestImage, type SectionFile } from "./sections";

const files = import.meta.glob<SectionFile>("../sections/*.astro", { eager: true });

/** The sections this theme has a file for, and which of them holds the largest picture. */
export function drawn(stored: HomeSection[]) {
  const sections = stored.flatMap((section) => {
    const Section = files[`../sections/${section.type}.astro`]?.default;
    return Section ? [{ section, Section }] : [];
  });
  const largest = sections.find(({ section }) => largestImage(section))?.section;
  const [firstRow] = stored.flatMap((s) =>
    s.type === "products" && s.layout === "row" ? [s] : [],
  );
  return { sections, largest, lcp: largest && largestImage(largest), firstRow };
}
