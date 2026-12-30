import type { HomeSection, Image, ShopModel } from "@platform/storefront-sdk/types";
import {
  CAROUSEL_SIZES,
  cardImage,
  HERO_SIZES,
  PROMO_SIZES,
  SPOTLIGHT_SIZES,
  TEXT_PICTURE_SIZES,
} from "./images";

type Of<T extends HomeSection["type"]> = Extract<HomeSection, { type: T }>;

export interface SectionProps<T extends HomeSection["type"]> {
  section: Of<T>;
  shop: ShopModel;
  holdsLargestImage: boolean;
  firstRow?: Of<"products">;
  /** On a content page: another section stands above this one. */
  follows?: boolean;
}

export interface HeadingProps {
  id: string;
  title: string;
  subtitle?: string;
  /** "View all" target and its label (both or neither). */
  link?: { href: string; label: string };
}

export interface SectionFile {
  default: (props: SectionProps<HomeSection["type"]>) => unknown;
}

export function largestImage(section: HomeSection): { image: Image; sizes: string } | undefined {
  const as = (image: Image | null | undefined, sizes: string) =>
    image ? { image, sizes } : undefined;
  if (section.type === "hero") return as(section.image, HERO_SIZES);
  if (section.type === "text_picture") return as(section.image, TEXT_PICTURE_SIZES);
  if (section.type === "categories" && section.layout === "large")
    return as(section.tiles[0]?.image, PROMO_SIZES);
  if (section.type === "products") {
    const card = section.products[0]?.images[0];
    return as(card && cardImage(card), section.layout === "row" ? CAROUSEL_SIZES : SPOTLIGHT_SIZES);
  }
}
