import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const css = readFileSync(new URL("./theme.css", import.meta.url), "utf8");

const block = (selector: string) => {
  const start = css.indexOf(`\n${selector} {`);
  return Object.fromEntries(
    [...css.slice(start, css.indexOf("\n}", start)).matchAll(/--([\w-]+):\s*([^;]+);/g)].map(
      ([, name = "", value = ""]) => [name, value],
    ),
  );
};
const light = block(":root");
const modes = { light, dark: { ...light, ...block(".dark") } };

type Rgb = [number, number, number];

function colour(tokens: Record<string, string>, name: string): Rgb {
  const value = tokens[name];
  if (value === undefined) throw new Error(`no token --${name}`);
  const alias = value.match(/^var\(--([\w-]+)\)$/);
  if (alias) return colour(tokens, alias[1] ?? "");
  const hex = value.replace(/^#(.)(.)(.)$/, "#$1$1$2$2$3$3");
  if (!/^#[\da-f]{6}$/i.test(hex)) throw new Error(`--${name}: ${value} is not a colour`);
  return [1, 3, 5].map((i) => Number.parseInt(hex.slice(i, i + 2), 16)) as Rgb;
}

const luminance = (rgb: Rgb) => {
  const [r, g, b] = rgb.map((c) => {
    const s = c / 255;
    return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  }) as Rgb;
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const contrast = (a: Rgb, b: Rgb) => {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x) as [number, number];
  return (hi + 0.05) / (lo + 0.05);
};

const surfaces = ["ground", "background", "subtle", "card"];
const on = (text: string, ...grounds: string[]) => grounds.map((g) => [text, g] as const);
const tones = ["success", "warning", "error", "info", "neutral", "turn"];

const texts = [
  ...["foreground", "heading", "muted-foreground", "faint-foreground", "accent-700"].flatMap((t) =>
    on(t, ...surfaces, "control-bg"),
  ),
  ...on("foreground", "selected", ...tones.map((tone) => `${tone}-50`)),
  ...on("muted-foreground", "selected", "neutral-50", "track"),
  ...on("neutral-700", "ground", "nav-current"),
  ...on("primary-foreground", "primary", "primary-hover"),
  ...on("danger-foreground", "error-600"),
  ...on("turn-foreground", "turn"),
  ...on("toast-fg", "toast-bg"),
  ...on("ground", "heading"),
  ...tones.flatMap((tone) => [
    ...on(`${tone}-700`, `${tone}-50`),
    ...on(`badge-${tone}-fg`, `badge-${tone}-bg`),
  ]),
  ...["error", "warning", "success"].flatMap((tone) => on(`${tone}-700`, ...surfaces)),
];
const shapes = [
  ...["input", "ring", "accent-600", "primary"].flatMap((t) => on(t, ...surfaces)),
  ...on("chart-bar", "background"),
  ...["success", "warning", "error", "info", "neutral"].flatMap((tone) =>
    on(`${tone}-600`, `${tone}-50`, "background"),
  ),
];

describe.each(Object.entries(modes))("the %s colours", (_, tokens) => {
  const ratio = ([mark, ground]: readonly [string, string]) =>
    contrast(colour(tokens, mark), colour(tokens, ground));
  const below = (pairs: readonly (readonly [string, string])[], least: number) =>
    pairs
      .filter((pair) => ratio(pair) < least)
      .map((pair) => `${pair.join(" on ")} is ${ratio(pair).toFixed(2)}`);

  it("give every text at least 4.5:1", () => expect(below(texts, 4.5)).toEqual([]));
  it("give every outline, icon and bar at least 3:1", () => expect(below(shapes, 3)).toEqual([]));
});
