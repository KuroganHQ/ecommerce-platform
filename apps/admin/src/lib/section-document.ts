import type { Schemas } from "./api.ts";
import type { BuiltInType, Home, InShop, Revision } from "./home-page.ts";
import type { PreviewPlace } from "./preview-place.ts";

interface Sections {
  hero?: Schemas["HomeHero"];
  sections: Schemas["HomeSection"][];
}

export type Version = Sections & Omit<Schemas["PageVersion"], "sections">;

export interface Loaded
  extends Sections,
    Omit<Schemas["PageEditor"], "sections" | "draft">,
    Partial<Pick<Home, "hero_test" | "home_test" | "winner_since">> {
  draft?: (Sections & Pick<Schemas["PageDraft"], "id">) | null;
}

export type PublishWhen = Schemas["PublishWhen"];
export type SectionKind = BuiltInType | "hero";

export interface SectionDocument {
  name: string;
  offers: readonly SectionKind[];
  onlyShows: (theme: Pick<Loaded, "supported_sections">) => SectionKind | undefined;
  read: () => Promise<Loaded>;
  save: (
    draft: Sections & Pick<Schemas["HomeDraft"], "winner_since"> & { revision: Revision },
  ) => Promise<string>;
  discard: (draft: string) => Promise<unknown>;
  publish: (seen: Revision, when?: PublishWhen) => Promise<{ said: string; now: Revision }>;
  versions: () => Promise<Version[]>;
  restore: (version: string) => Promise<unknown>;
  preview: (at: Schemas["HomePreview"]) => Promise<string>;
  changedAt?: () => string;
  accepted?: () => number;
  draws?: (at: InShop) => void;
  takenDown?: () => Revision | undefined;
  path: (locale: string) => string;
  placeHere: (place: PreviewPlace, locale: string) => PreviewPlace | undefined;
  notInShop?: () => boolean;
  askForTitle?: (locale: string) => (() => void) | undefined;
  test?: (draft: string) => Promise<string>;
  liveChanged: () => void;
  texts: () => {
    publish: string;
    nothingToPublish: string;
    seen: string;
    lost: string;
    theirsTitle: string;
  };
}
