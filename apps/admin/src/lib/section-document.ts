import type { Schemas } from "./api.ts";
import type { BuiltInType, Home } from "./home-page.ts";
import type { PreviewPlace } from "./preview-place.ts";

interface Sections {
  /** Absent on a page that does not start with one. */
  hero?: Schemas["HomeHero"];
  sections: Schemas["HomeSection"][];
}

export type Version = Sections & Omit<Schemas["PageVersion"], "sections">;

export interface Loaded
  extends Sections,
    Omit<Schemas["PageEditor"], "sections" | "draft">,
    Partial<Pick<Home, "hero_test" | "home_test" | "winner_since">> {
  draft?: (Sections & Pick<Schemas["PageDraft"], "id" | "live_changed">) | null;
}

export type SectionKind = BuiltInType | "hero";

/** What the section editor needs to know of the page it edits. */
export interface SectionDocument {
  /** Names the page in the query cache. */
  name: string;
  /** What "Add section" offers. A page that offers a hero may also have none. */
  offers: readonly SectionKind[];
  /** The only section that shows on this page in a theme that does not use sections. */
  onlyShows: (theme: Pick<Loaded, "supported_sections">) => SectionKind | undefined;
  read: () => Promise<Loaded>;
  save: (
    draft: Sections & Pick<Schemas["HomeDraft"], "winner_since"> & { revision: Home["revision"] },
  ) => Promise<string>;
  discard: () => Promise<unknown>;
  /** Says what happened. `draft` is null when only the page itself is not in the shop yet. */
  publish: (draft: string | null, from?: string) => Promise<string>;
  versions: () => Promise<Version[]>;
  restore: (version: string) => Promise<unknown>;
  preview: (at: Schemas["HomePreview"]) => Promise<string>;
  /** Changes when something else on the page changed, such as its title. */
  stamp?: () => string;
  /** Its path in the shop, without the language. */
  path: (locale: string) => string;
  /** Where on this page a place in the preview is; undefined when it did something itself. */
  place: (place: PreviewPlace, locale: string) => PreviewPlace | undefined;
  /** Nobody sees the page yet, so it can be published also without a change. */
  notInShop?: () => boolean;
  /** Write the title of the page in this language first; undefined when it has one. */
  titleFor?: (locale: string) => (() => void) | undefined;
  /** Makes an A/B test of the draft and says its id. */
  test?: (draft: string) => Promise<string>;
  liveChanged: () => void;
  texts: () => {
    publish: string;
    nothingToPublish: string;
    /** What the preview shows while there is nothing to publish. */
    seen: string;
    lost: string;
    theirsTitle: string;
  };
}
