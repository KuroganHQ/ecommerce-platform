import { readFile } from "node:fs/promises";
import { describe, expect, it } from "vitest";
import {
  type Component,
  isBlank,
  itemsOf,
  linkedOnlyByPicture,
  pictureOf,
  placeProblem,
  settingAt,
  shownText,
  textPlaces,
  textsOf,
  titleOf,
  untranslatedAt,
  type Values,
  valueAt,
} from "./component-form.ts";

const fixtures = JSON.parse(
  await readFile(new URL("../../../../fixtures/components/schemas.json", import.meta.url), "utf8"),
) as { good: { stored: Component }[] };
const component = fixtures.good[0]?.stored as Component;

const values = {
  story: { cs: "Příběh", sk: "Príbeh" },
  photo: { asset_id: "a", alt: { cs: "Dílna" } },
  logos: [
    { image: { asset_id: "b", decorative: true }, heading: { cs: "Bobr" } },
    { image: { asset_id: "c", alt: { cs: "Vydra" } } },
  ],
};

describe("the values of a component", () => {
  it("finds every text and its place", () => {
    const places = textPlaces(component.settings, values).map(([place]) => place);
    expect(places).toEqual([
      "heading",
      "note",
      "story",
      "body",
      "photo.alt",
      "more.label",
      "logos.0.heading",
      "logos.1.image.alt",
      "logos.1.heading",
    ]);
  });

  it("names the first text that a language lacks", () => {
    expect(untranslatedAt(component, values, "sk")).toBe("photo.alt");
    expect(untranslatedAt(component, values, "cs")).toBeUndefined();
    expect(untranslatedAt(component, { logos: values.logos }, "sk")).toBe("logos.0.heading");
  });

  it("calls a section and an item by their first text", () => {
    expect(titleOf(component.settings, values, ["sk", "cs"])).toBe("Príbeh");
    const formatted = { body: { cs: "<p>Text</p>" }, photo: values.photo };
    expect(titleOf(component.settings, formatted, ["cs"])).toBe("Dílna");
    const logos = settingAt(component.settings, "logos")?.setting;
    const item = logos?.type === "list" ? logos.item : [];
    expect(titleOf(item, itemsOf(values.logos)[1] ?? {}, ["sk"])).toBe("Vydra");
    expect(titleOf(item, {}, ["sk"])).toBe("");
  });

  it.each([
    [undefined, true],
    [{ cs: " " }, true],
    [{ label: {}, href: "" }, true],
    [[{}, { heading: { cs: "" } }], true],
    [{ asset_id: "a", alt: {} }, false],
    [["p"], false],
    [0, false],
    [false, false],
  ])("knows whether %j is still to be filled in: %j", (value, blank) => {
    expect(isBlank(value)).toBe(blank);
  });

  it("finds the picture that a refusal is about", () => {
    expect(pictureOf(valueAt(values, "logos.1.image"))?.asset_id).toBe("c");
    expect(valueAt(values, "logos.7.image.alt")).toBeUndefined();
  });

  it("survives values of another version of the component", () => {
    const old = { heading: "text", photo: "a", logos: { a: 1 }, more: [], story: { cs: 5 } };
    expect(textPlaces(component.settings, old).every(([, t]) => !Object.keys(t).length)).toBe(true);
    expect(pictureOf("a")).toBeUndefined();
    expect(textsOf(null)).toEqual({});
    expect(itemsOf([null, { a: 1 }])).toEqual([{}, { a: 1 }]);
  });

  it("asks for a name when a picture is all that a link has", () => {
    const image = { asset_id: "a", decorative: true };
    const only = (item: Values) => linkedOnlyByPicture(component.settings, item);
    expect(only({ photo: image, link: "/blog" })).toBe(true);
    expect(only({ photo: image, link: " " })).toBe(false);
    expect(only({ photo: image, link: "/blog", heading: { cs: "Bobr" } })).toBe(false);
    const problem = placeProblem(component, { photo: image, link: "/blog" }, "photo.alt");
    expect(problem).toEqual({ key: "components.describeLink", limits: {} });
  });

  it.each([
    ["heading", { key: "homePage.tooLong", limits: { max: 60 } }],
    ["story", { key: "homePage.tooManyParagraphs", limits: { max: 20 } }],
    ["body", { key: "homePage.tooLong", limits: { max: 5000 } }],
    ["logos", { key: "components.tooMany", limits: { extra: 2, max: 12 } }],
    ["goods", { key: "components.tooMany", limits: { extra: 1, max: 8 } }],
    ["logos.3.heading", { key: "homePage.tooLong", limits: { max: 40 } }],
    ["logos.3.image.alt", { key: "homePage.describe", limits: {} }],
    ["link", { key: "errors.invalid_href", limits: {} }],
    ["more.href", { key: "errors.invalid_href", limits: {} }],
    ["more.label", { key: "homePage.tooLong", limits: { max: 30 } }],
    ["columns", { key: "components.numberRange", limits: { min: -2, max: 6 } }],
    ["gone", undefined],
  ])("says what is wrong at %s", (place, message) => {
    const full = {
      story: { cs: "a\n".repeat(21) },
      logos: Array.from({ length: 14 }, () => ({})),
      goods: Array.from({ length: 9 }, (_, i) => String(i)),
    };
    expect(placeProblem(component, full, place, "cs")).toEqual(message);
  });

  it("shows a name in English when the language of the admin has none", () => {
    expect(shownText({ en: "Logos", cs: "Loga" }, "cs")).toBe("Loga");
    expect(shownText({ en: "Logos", cs: "Loga" }, "sk")).toBe("Logos");
  });
});
