import {
  type PageForm,
  type SectionForm,
  TEXT_LIMITS,
  type Texts,
  textLength,
} from "./home-page.ts";

const PARTS = ["heading", "text", "image", "button"] as const;
type Part = (typeof PARTS)[number];
const ELSEWHERE = ["logo", "menu", "page", "post", "category", "theme"] as const;

export type Elsewhere = { kind: (typeof ELSEWHERE)[number] } | { kind: "product"; id: string };
export type PreviewPlace = { kind: "section"; id: string; part?: Part } | Elsewhere;

export interface PreviewText {
  id: string;
  part: Part;
  text: string;
}

const UUID = /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;

export function readPlace(sent: unknown): PreviewPlace | undefined {
  if (typeof sent !== "object" || sent === null) return undefined;
  const { kind, id, part } = sent as Record<string, unknown>;
  if (kind === "section" && typeof id === "string")
    return { kind, id, part: PARTS.find((p) => p === part) };
  if (kind === "product") return typeof id === "string" && UUID.test(id) ? { kind, id } : undefined;
  const other = ELSEWHERE.find((k) => k === kind);
  return other && { kind: other };
}

const FIELDS: Record<SectionForm["type"] | "hero", Partial<Record<Part, string>>> = {
  hero: { heading: "title", text: "subtitle", image: "image", button: "cta" },
  categories: { heading: "heading", image: "category_ids", button: "category_ids" },
  products: { heading: "heading" },
  for_you: {},
  blog: { heading: "heading" },
  text_picture: { heading: "heading", text: "text", image: "image", button: "label" },
};
export const fieldAt = (type: keyof typeof FIELDS, part: Part | undefined) =>
  part && FIELDS[type][part];

export function textsShownWhileTyping(
  now: PageForm,
  saved: PageForm,
  locale: string,
): PreviewText[] {
  const changed = (
    id: string,
    part: Part,
    field: string,
    typed: Texts,
    before: Texts | undefined,
  ): PreviewText[] => {
    const text = typed[locale]?.trim() ?? "";
    const shows =
      text && text !== before?.[locale] && textLength(text) <= (TEXT_LIMITS[field] ?? 0);
    return shows ? [{ id, part, text }] : [];
  };
  const hero = (part: Part, field: "title" | "subtitle" | "cta") =>
    changed("hero", part, field, now.hero[field], saved.hero[field]);
  return [
    ...hero("heading", "title"),
    ...hero("text", "subtitle"),
    ...hero("button", "cta"),
    ...now.sections.flatMap((s) => {
      const before = saved.sections.find(({ id }) => id === s.id);
      return [
        ...changed(s.id, "heading", "heading", s.heading, before?.heading),
        ...changed(s.id, "button", "label", s.label, before?.label),
      ];
    }),
  ];
}
