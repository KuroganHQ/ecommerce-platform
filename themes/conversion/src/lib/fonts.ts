import tokens from "../../theme.tokens.json";
import atelierDisplay from "../fonts/atelier-display-latin-ext.woff2?url";
import figtree from "../fonts/figtree-latin-ext.woff2?url";
import sofia from "../fonts/sofia-sans-semi-condensed-latin-ext.woff2?url";

const FILES: Record<string, string> = {
  "Atelier Display": atelierDisplay,
  Figtree: figtree,
  "Sofia Sans Semi Condensed": sofia,
};

const fonts: Record<string, string | undefined> = tokens.fonts;
const heading = fonts.display?.split(",")[0]?.replace(/["']/g, "").trim();

export const headingFont = heading && FILES[heading];
