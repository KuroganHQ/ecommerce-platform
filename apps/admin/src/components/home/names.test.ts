import { describe, expect, it, vi } from "vitest";
import type { Schemas } from "../../lib/api.ts";

vi.stubGlobal("document", { documentElement: {} });
vi.stubGlobal("localStorage", { getItem: () => "en", setItem: () => undefined });
const { lostSections } = await import("./names.ts");

type Section = Schemas["HomeSection"];
const hero = (cs: string): Section => ({ id: "hero", type: "hero", title: { cs } });
const story = (cs: string): Section => ({
  id: `s-${cs.toLowerCase()}`,
  type: "text_picture",
  heading: { cs },
  text: { cs },
});
const blog: Section = { id: "home-blog", type: "blog" };
const text: Section = { id: "page-text", type: "page_text", blocks: {} };
const theme = (home: Section[], pages: Section[]) => ({
  isError: false,
  data: {
    lost_sections: home,
    lost_on_pages: pages,
    lost_components: [],
  } as unknown as Schemas["RevisionDetail"],
});

describe("the sections a theme version would drop", () => {
  it("are named for the home page and for several pages with banners, in any order", () => {
    const pages = [hero("Akce"), story("Dílna"), hero("Zima"), blog, text, story("Dílna")];
    const said = lostSections(theme([blog, hero("Léto")], pages));
    expect(said).toContain("Blog, Main banner");
    expect(said).toContain("Main banner, Text and picture: Dílna, Blog, Text of the page");
  });

  it("are not mentioned when there are none", () => {
    expect(lostSections(theme([], []))).toBe("");
  });
});
