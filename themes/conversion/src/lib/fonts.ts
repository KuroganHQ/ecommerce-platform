import tokens from "../../theme.tokens.json";
import archivo from "../fonts/archivo-latin-ext.woff2?url";
import atelierDisplay from "../fonts/atelier-display-latin-ext.woff2?url";
import bricolage from "../fonts/bricolage-grotesque-latin-ext.woff2?url";
import cormorant from "../fonts/cormorant-garamond-latin-ext.woff2?url";
import figtree from "../fonts/figtree-latin-ext.woff2?url";
import fraunces from "../fonts/fraunces-latin-ext.woff2?url";
import hanken from "../fonts/hanken-grotesk-latin-ext.woff2?url";
import nunito from "../fonts/nunito-latin-ext.woff2?url";
import sofia from "../fonts/sofia-sans-semi-condensed-latin-ext.woff2?url";
import sora from "../fonts/sora-latin-ext.woff2?url";

const FILES: Record<string, string> = {
  Archivo: archivo,
  "Atelier Display": atelierDisplay,
  "Bricolage Grotesque": bricolage,
  "Cormorant Garamond": cormorant,
  Figtree: figtree,
  Fraunces: fraunces,
  "Hanken Grotesk": hanken,
  Nunito: nunito,
  "Sofia Sans Semi Condensed": sofia,
  Sora: sora,
};

const fonts: Record<string, string | undefined> = tokens.fonts;
const heading = fonts.display?.split(",")[0]?.replace(/["']/g, "").trim();

export const headingFont = heading && FILES[heading];
