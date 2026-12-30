import type { Schemas } from "./api.ts";
import type { Home } from "./home-page.ts";

export type Version = Schemas["HomeVersion"];

/** What the section editor needs to know of the page it edits. */
export interface SectionDocument {
  name: string;
  read: () => Promise<Home>;
  save: (draft: Schemas["HomeDraft"]) => Promise<string>;
  discard: () => Promise<unknown>;
  publish: (draft: string) => Promise<unknown>;
  versions: () => Promise<Version[]>;
  restore: (version: string) => Promise<unknown>;
  preview: (at: Schemas["HomePreview"]) => Promise<string>;
  /** Makes an A/B test of the draft and says its id. */
  test: (draft: string) => Promise<string>;
  liveChanged: () => void;
}
