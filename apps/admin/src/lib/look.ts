import type { Schemas } from "./api.ts";
import type { TokenGroups } from "./themes.ts";

type Rgb = [number, number, number];
type Pair = Schemas["ContrastPair"];

export type Changes = Record<string, string>;

const GROUPS = ["colors", "fonts", "radius"] as const;

export function withChanges(live: TokenGroups, changes: Changes): TokenGroups {
  const group = (g: keyof TokenGroups) =>
    Object.fromEntries(Object.entries(live[g]).map(([k, v]) => [k, changes[`${g}.${k}`] ?? v]));
  return { colors: group("colors"), fonts: group("fonts"), radius: group("radius") };
}

export const trimmed = (changes: Changes): Changes =>
  Object.fromEntries(Object.entries(changes).map(([key, value]) => [key, value.trim()]));

/** Without what was typed and put back to its value in `start`. */
export const realChanges = (changes: Changes, start: TokenGroups): Changes => {
  const differs = new Set(changedKeys(start, withChanges(start, trimmed(changes))));
  return Object.fromEntries(Object.entries(changes).filter(([key]) => differs.has(key)));
};

export const changedKeys = (a: TokenGroups, b: TokenGroups): string[] =>
  GROUPS.flatMap((g) =>
    [...new Set([...Object.keys(a[g]), ...Object.keys(b[g])])]
      .filter((k) => a[g][k] !== b[g][k])
      .map((k) => `${g}.${k}`),
  );

export const after = (now: Changes, sent: Changes): Changes =>
  Object.fromEntries(Object.entries(now).filter(([key, value]) => sent[key] !== value));

const HEX = /^#[0-9a-f]{6}$/i;
const OKLCH = /^oklch\(\s*([0-9.]+)(%?)\s+([0-9.]+)\s+([0-9.]+)\s*\)$/;

const curve = (x: number) => (x <= 0.0031308 ? 12.92 * x : 1.055 * x ** (1 / 2.4) - 0.055);
const linear = (x: number) => (x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4);

function oklchToRgb(value: string): Rgb | undefined {
  const [, light, percent, chroma, hue] = OKLCH.exec(value) ?? [];
  const l = Number(light) / (percent ? 100 : 1);
  const angle = (Number(hue) * Math.PI) / 180;
  const a = Number(chroma) * Math.cos(angle);
  const b = Number(chroma) * Math.sin(angle);
  const x = (l + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const y = (l - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const z = (l - 0.0894841775 * a - 1.291485548 * b) ** 3;
  const rgb: Rgb = [
    curve(4.0767416621 * x - 3.3077115913 * y + 0.2309699292 * z),
    curve(-1.2684380046 * x + 2.6097574011 * y - 0.3413193965 * z),
    curve(-0.0041960863 * x - 0.7034186147 * y + 1.707614701 * z),
  ];
  return rgb.some(Number.isNaN) ? undefined : rgb;
}

const hexToRgb = (value: string): Rgb => {
  const part = (at: number) => Number.parseInt(value.slice(at, at + 2), 16) / 255;
  return [part(1), part(3), part(5)];
};

const toRgb = (value: string) => (HEX.test(value) ? hexToRgb(value) : oklchToRgb(value));

export function inScreenColours(value: string): boolean {
  const halfAStep = 0.5 / 255;
  return !!toRgb(value)?.every((x) => x >= -halfAStep && x <= 1 + halfAStep);
}

const onScreen = (rgb: Rgb) =>
  rgb.map((x) => linear(Math.round(Math.min(1, Math.max(0, x)) * 255) / 255)) as Rgb;

function lightness(value: string): number | undefined {
  const [, light, percent] = OKLCH.exec(value) ?? [];
  if (light) return Number(light) / (percent ? 100 : 1);
  if (!HEX.test(value)) return undefined;
  const [r, g, b] = onScreen(hexToRgb(value));
  return (
    0.2104542553 * Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459945 * b) +
    0.793617785 * Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b) -
    0.0040720468 * Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b)
  );
}

function luminance(colors: Record<string, string>, key: string): number | undefined {
  let value = colors[key];
  if (key === "buy-label") {
    const l = lightness(colors.buy ?? "");
    value = l === undefined ? undefined : `oklch(${buyLabelLightness(l)} 0 0)`;
  }
  const rgb = value === undefined ? undefined : toRgb(value);
  if (!rgb) return undefined;
  const [r, g, b] = onScreen(rgb);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

const BUY_LABEL_TURNS = 0.6;
const buyLabelLightness = (l: number) =>
  Math.min(1, Math.max(0, (BUY_LABEL_TURNS - l) * 1000)).toFixed(6);

export function contrast(colors: Record<string, string>, { text, on }: Omit<Pair, "min">) {
  const [a, b] = [luminance(colors, text), luminance(colors, on)];
  if (a === undefined || b === undefined) return undefined;
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}

const colorsOf = ({ text, on }: Pair) => [
  ...new Set([text === "buy-label" ? "buy" : text, on].map((key) => `colors.${key}`)),
];

export interface HardToRead extends Pair {
  ratio: number;
  marked: string[];
}

export function hardToRead(
  shown: TokenGroups,
  live: TokenGroups,
  pairs: readonly Pair[],
): HardToRead[] {
  const edited = new Set(changedKeys(live, shown));
  return pairs.flatMap((pair) => {
    const ratio = contrast(shown.colors, pair);
    const marked = colorsOf(pair).filter((key) => edited.has(key));
    return ratio !== undefined && ratio < pair.min && marked.length > 0
      ? [{ ...pair, ratio, marked }]
      : [];
  });
}

const REFUSED = /([a-z0-9-]+) on ([a-z0-9-]+) is ([0-9.]+):1, below ([0-9.]+):1/g;

export const refusedPairs = (detail: string): HardToRead[] =>
  [...detail.matchAll(REFUSED)].map(([, text = "", on = "", ratio, min]) => {
    const pair = { text, on, min: Number(min) };
    return { ...pair, ratio: Number(ratio), marked: colorsOf(pair) };
  });
