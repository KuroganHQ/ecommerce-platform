import tokens from "../../theme.tokens.json";
import atelierDisplay from "../fonts/atelier-display-latin-ext.woff2?url";
import figtree from "../fonts/figtree-latin-ext.woff2?url";

const FILES: Record<string, string> = {
  "Atelier Display": atelierDisplay,
  Figtree: figtree,
};

export const headingFont =
  FILES[tokens.fonts.display.split(",")[0]?.replaceAll('"', "").trim() ?? ""];
