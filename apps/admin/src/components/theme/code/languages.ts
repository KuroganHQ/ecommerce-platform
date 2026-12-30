import { css } from "@codemirror/lang-css";
import { html, htmlLanguage } from "@codemirror/lang-html";
import { javascript, typescriptLanguage } from "@codemirror/lang-javascript";
import { json } from "@codemirror/lang-json";
import { LanguageSupport } from "@codemirror/language";
import type { Extension } from "@codemirror/state";
import { parseMixed } from "@lezer/common";
import { extension } from "../../../lib/theme-code.ts";

const FRONTMATTER = /^---\r?\n([\s\S]*?)^---/m;

/** Close enough: HTML with its styles and scripts, and TypeScript between the first two `---`. */
const astro = () =>
  new LanguageSupport(
    htmlLanguage.configure({
      dialect: "selfClosing",
      wrap: parseMixed((node, input) => {
        if (!node.type.isTop) return null;
        const found = FRONTMATTER.exec(input.read(0, input.length));
        if (found?.index !== 0 || !found[1]) return null;
        const from = found[0].indexOf(found[1]);
        return {
          parser: typescriptLanguage.parser,
          overlay: [{ from, to: from + found[1].length }],
        };
      }),
    }),
    [html().support, javascript().support],
  );

export function languageOf(path: string): Extension {
  switch (extension(path)) {
    case "astro":
      return astro();
    case "ts":
    case "js":
    case "mjs":
      return javascript({ typescript: true });
    case "tsx":
    case "jsx":
      return javascript({ typescript: true, jsx: true });
    case "css":
      return css();
    case "json":
      return json();
    case "svg":
    case "html":
      return html();
    default:
      return [];
  }
}
