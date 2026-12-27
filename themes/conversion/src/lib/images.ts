import type { Image } from "@platform/storefront-sdk/types";
import { GALLERY_SIZES } from "./gallery";
import { type Variants, variants } from "./theme";

/**
 * `sizes` of every image slot, in one place. They must describe the rendered width exactly:
 * a loose guess (plain `50vw`) makes the browser pick the next, 2-4× heavier variant, and the
 * LCP preload must use the same value as its `<img>` (`lcpImage()` pairs them). Change a grid
 * or a container width → change the matching line here. A photo from edge to edge says
 * `100vw - 1px`: at 412 px and DPR 1.75 the exact width needs 721 px, one more than the 720 w file.
 */
const inVariant = <P extends keyof Variants>(part: P, sizes: Record<Variants[P], string>) =>
  sizes[variants[part]];

const inBox = variants.card === "facts" || variants.card === "tag";

/** Product grids: 2 columns, 3 from 48rem, 4 from 64rem, inside the 80rem container. */
export const CARD_SIZES =
  "(min-width: 80rem) 18.5rem, (min-width: 64rem) calc(25vw - 2rem), (min-width: 48rem) calc(33vw - 2rem), calc(50vw - 1.5rem)";

/** Home "for you" grid (island): 2 columns (0.75rem gap), 4 from 48rem (1.5rem gaps). */
export const FOR_YOU_SIZES =
  "(min-width: 80rem) 18.125rem, (min-width: 48rem) calc(25vw - 1.875rem), calc(50vw - 1.375rem)";

/** Home "shop by category" tiles: 3 columns on phones (0.75rem gaps), 6 from 48rem (1.5rem). */
export const TILE_SIZES = inVariant("home", {
  panels:
    "(min-width: 80rem) 11.5rem, (min-width: 48rem) calc(16.6vw - 1.75rem), calc(33.3vw - 1.2rem)",
  editorial: "(min-width: 96rem) 22.6rem, (min-width: 48rem) calc(25vw - 1.4rem), calc(50vw - 1px)",
  shelves: "(min-width: 48rem) 3rem, 2.5rem",
  poster: "(min-width: 96rem) 30rem, (min-width: 48rem) calc(33.3vw - 2rem), calc(50vw - 1.375rem)",
});

/** Home hero photo: full card width on phones, 6/12 of the card from 48rem, 5/12 from 64rem. */
export const HERO_SIZES = inVariant("home", {
  panels:
    "(min-width: 80rem) 32rem, (min-width: 64rem) calc(41.7vw - 1.25rem), (min-width: 48rem) calc(50vw - 1.5rem), calc(100vw - 2rem)",
  editorial: "(min-width: 48rem) 50vw, calc(100vw - 1px)",
  shelves: "(min-width: 80rem) 28rem, (min-width: 48rem) 36vw, 38vw",
  poster: "(min-width: 48rem) 100vw, calc(100vw - 1px)",
});

export const TEXT_PICTURE_SIZES = inVariant("home", {
  panels: "(min-width: 80rem) 38.5rem, (min-width: 48rem) calc(50vw - 1.5rem), calc(100vw - 2rem)",
  editorial: "(min-width: 48rem) 50vw, calc(100vw - 1px)",
  shelves: "(min-width: 80rem) 38.5rem, (min-width: 48rem) calc(50vw - 1.5rem), calc(100vw - 2rem)",
  poster: "(min-width: 96rem) 61rem, (min-width: 48rem) calc(66.7vw - 2.9rem), calc(100vw - 1px)",
});

/** Home lead-category card photo: 2/5 of the card (half the container from 48rem). */
export const PROMO_SIZES = inVariant("home", {
  panels: "(min-width: 80rem) 13rem, (min-width: 48rem) calc(20vw - 3rem), calc(40vw - 2.5rem)",
  editorial:
    "(min-width: 96rem) 45.75rem, (min-width: 48rem) calc(50vw - 2.25rem), calc(100vw - 1px)",
  shelves: "(min-width: 48rem) 5rem, 3.5rem",
  poster:
    "(min-width: 96rem) 30.4rem, (min-width: 64rem) calc(33.3vw - 2rem), (min-width: 48rem) calc(50vw - 2.5rem), calc(100vw - 2rem)",
});

export const PROMO_LAST_SIZES =
  "(min-width: 96rem) 30.4rem, (min-width: 64rem) calc(33.3vw - 2rem), (min-width: 48rem) calc(100vw - 4rem), calc(100vw - 2rem)";

/** Home side-category card photos (the two next to the lead card): 6rem, 8rem from 48rem. */
export const PROMO_SIDE_SIZES = "(min-width: 48rem) 8rem, 6rem";

const SHELF_SIZES =
  "(min-width: 80rem) 14.8rem, (min-width: 64rem) calc(20vw - 1.2rem), (min-width: 48rem) calc(25vw - 1.31rem), min(44vw, 13rem)";
const SHELF_GRID_SIZES =
  "(min-width: 80rem) 14.8rem, (min-width: 64rem) calc(20vw - 1.2rem), (min-width: 48rem) calc(33.3vw - 1.5rem), calc(50vw - 1.25rem)";

/** Home best-seller rail: 68vw (max 18rem) cards on phones, 4 per view from 48rem. Costs ~150 ms
    of lab home LCP against 44vw (SHOP-92 moved the hard limit to 2 s for it). */
export const CAROUSEL_SIZES = inVariant("home", {
  panels: inBox
    ? "(min-width: 80rem) 17rem, (min-width: 48rem) calc(25vw - 3rem), min(68vw - 1.125rem, 16.875rem)"
    : "(min-width: 80rem) 18.125rem, (min-width: 48rem) calc(25vw - 1.875rem), min(68vw, 18rem)",
  editorial:
    "(min-width: 96rem) 30.4rem, (min-width: 48rem) calc(33.3vw - 1.7rem), min(66vw, 20rem)",
  shelves: {
    facts: "8rem",
    tag: "(min-width: 80rem) 13.6rem, (min-width: 64rem) calc(20vw - 2.325rem), (min-width: 48rem) calc(25vw - 2.44rem), min(44vw - 1.125rem, 11.875rem)",
    price: SHELF_SIZES,
    quiet: SHELF_SIZES,
  }[variants.card],
  poster: "(min-width: 96rem) 22.25rem, (min-width: 48rem) calc(25vw - 1.75rem), min(72vw, 20rem)",
});

/** Home category spotlight: the lead product spans 2 of 4 columns (all 2 on phones). */
export const SPOTLIGHT_SIZES = inVariant("home", {
  panels: inBox
    ? "(min-width: 80rem) 36.625rem, (min-width: 48rem) calc(50vw - 3.375rem), calc(100vw - 3.125rem)"
    : "(min-width: 80rem) 37.75rem, (min-width: 48rem) calc(50vw - 2.25rem), calc(100vw - 2rem)",
  editorial:
    "(min-width: 96rem) 61rem, (min-width: 48rem) calc(66.7vw - 2.9rem), calc(100vw - 1px)",
  shelves: inBox
    ? "(min-width: 80rem) 13.6rem, (min-width: 64rem) calc(20vw - 2.2rem), (min-width: 48rem) calc(33vw - 2.2rem), calc(50vw - 2.3rem)"
    : SHELF_GRID_SIZES,
  poster: "(min-width: 96rem) 45.5rem, (min-width: 48rem) calc(50vw - 2.5rem), calc(100vw - 2rem)",
});

/** Home category spotlight, the other cards: 4 columns from 48rem, 2 on phones. */
export const SPOTLIGHT_CARD_SIZES = inVariant("home", {
  panels: inBox
    ? "(min-width: 80rem) 17rem, (min-width: 48rem) calc(25vw - 3rem), calc(50vw - 2.5rem)"
    : "(min-width: 80rem) 18.125rem, (min-width: 48rem) calc(25vw - 1.875rem), calc(50vw - 1.375rem)",
  editorial:
    "(min-width: 96rem) 30.4rem, (min-width: 48rem) calc(33.3vw - 1.7rem), calc(50vw - 1px)",
  shelves: inBox
    ? "(min-width: 80rem) 13.6rem, (min-width: 64rem) calc(20vw - 2.2rem), (min-width: 48rem) calc(33vw - 2.2rem), calc(50vw - 2.3rem)"
    : SHELF_GRID_SIZES,
  poster:
    "(min-width: 96rem) 22.25rem, (min-width: 48rem) calc(25vw - 1.75rem), calc(50vw - 1.375rem)",
});

/** Home blog teasers: 3 columns from 48rem. */
export const BLOG_SIZES =
  "(min-width: 80rem) 24.5rem, (min-width: 48rem) calc(33vw - 2rem), calc(100vw - 2rem)";

/** Photo wall of the `stack` gallery: the wide first photo, and two in a row. */
export const STACK_SIZES =
  "(min-width: 80rem) 49rem, (min-width: 64rem) calc(100vw - 31rem), (min-width: 48rem) calc(100vw - 23.5rem), calc(100vw - 1px)";
export const STACK_HALF_SIZES =
  "(min-width: 80rem) 24.25rem, (min-width: 64rem) calc(50vw - 15.75rem), (min-width: 48rem) calc(50vw - 12rem), calc(100vw - 1px)";

/** Main photo of the `rail` gallery, beside upright thumbnails (3.5rem) when there are more. */
const RAIL_SIZES =
  "(min-width: 80rem) 28.125rem, (min-width: 48rem) calc(50vw - 7.375rem), calc(100vw - 2.125rem)";
const RAIL_SINGLE_SIZES =
  "(min-width: 80rem) 32.875rem, (min-width: 48rem) calc(50vw - 2.625rem), calc(100vw - 2.125rem)";

/** The first photo of a product page with `count` photos (its LCP preload). */
export const firstPhotoSizes = (count: number) =>
  inVariant("gallery", {
    strip: GALLERY_SIZES,
    stack: count % 2 === 1 ? STACK_SIZES : STACK_HALF_SIZES,
    rail: count > 1 ? RAIL_SIZES : RAIL_SINGLE_SIZES,
  });

/**
 * Drops srcset candidates wider than `max` px: a card never renders wider than ~300 CSS px, so
 * 960 w files only bloat the HTML (every card repeats its srcsets).
 */
export function capped(img: Image, max: number, min = 1): Image {
  const width = (candidate: string) => Number(/(\d+)w$/.exec(candidate)?.[1] ?? 0);
  const keep = (srcset: string) => {
    const fitting = srcset
      .split(",")
      .map((c) => c.trim())
      .filter((c) => width(c) <= max);
    const least = Math.min(min, Math.max(...fitting.map(width)));
    return fitting.filter((c) => width(c) >= least).join(", ");
  };
  return {
    ...img,
    srcset: keep(img.srcset),
    srcset_webp: keep(img.srcset_webp),
    srcset_fallback: keep(img.srcset_fallback),
  };
}

/** A product-card photo (a grid's LCP preload must use this same image). */
export const cardImage = (img: Image) => capped(img, 720, variants.card === "facts" ? 160 : 320);

/** Category and search grids beside the filter sidebar: 2 columns, 3 from 64rem. */
export const LISTING_SIZES = inVariant("listing", {
  sidebar:
    variants.card === "tag"
      ? "(min-width: 80rem) 12rem, (min-width: 64rem) calc((100vw - 25.75rem) / 3), (min-width: 48rem) calc((100vw - 22.75rem) / 2), calc(50vw - 2.375rem)"
      : "(min-width: 80rem) 18rem, (min-width: 64rem) calc((100vw - 23.5rem) / 3), (min-width: 48rem) calc((100vw - 21rem) / 2), calc(50vw - 1.5rem)",
  wide: "(min-width: 96rem) 30.4rem, (min-width: 48rem) calc(33.3vw - 1.7rem), calc(50vw - 1px)",
  dense:
    "(min-width: 80rem) 13.5rem, (min-width: 64rem) calc(33vw - 7.9rem), (min-width: 48rem) calc(50vw - 10.75rem), 8rem",
});
