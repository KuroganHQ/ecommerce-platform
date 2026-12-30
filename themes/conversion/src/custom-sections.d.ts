// Written by the build from src/sections/custom/*.json. Do not edit.
declare module "theme:components" {
  import type {
    CategoryTile,
    Image,
    Link,
    ProductCard,
    ShopModel,
  } from "@platform/storefront-sdk/types";

  export interface ComponentSettings {
    "columns": {
      /** Heading */
      heading?: string;
      /** Columns in a row */
      per_row: "2" | "3" | "4";
      /** Columns */
      columns: {
        /** Picture */
        image?: Image;
        /** Heading */
        heading?: string;
        /** Text */
        text: string[];
        /** Button */
        button?: Link;
      }[];
    };
    "logo-strip": {
      /** Heading */
      heading?: string;
      /** White background behind each logo */
      plate: boolean;
      /** Logos */
      logos: {
        /** Logo */
        image: Image;
        /** Link */
        link?: string;
      }[];
    };
    "opening-hours": {
      /** Heading */
      heading?: string;
      /** Days */
      days: {
        /** Day */
        day: string;
        /** Hours */
        hours: string;
      }[];
    };
  }

  export interface ComponentProps<K extends keyof ComponentSettings> {
    /** Unique on the page: build the ids of your own elements from it. */
    id: string;
    settings: ComponentSettings[K];
    shop: ShopModel;
  }
}
