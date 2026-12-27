import { expect, it } from "vitest";
import { capped } from "../src/lib/images.ts";

const photo = (...widths: number[]) => {
  const srcset = widths.map((w) => `/${w}.avif ${w}w`).join(", ");
  return { srcset, srcset_webp: srcset, srcset_fallback: srcset } as Parameters<typeof capped>[0];
};

it("drops the photo sizes a card never loads", () => {
  expect(capped(photo(160, 320, 640, 960), 720, 320).srcset).toBe("/320.avif 320w, /640.avif 640w");
});

it("keeps the largest size of a photo smaller than the smallest useful one", () => {
  expect(capped(photo(160, 300), 720, 320).srcset).toBe("/300.avif 300w");
});
