import { describe, expect, it } from "vitest";
import {
  altTextLocales,
  changedParts,
  codify,
  DraftError,
  draftFromProduct,
  draftToInput,
  eanValid,
  emptyDraft,
  errorPart,
  fillAltTextsLeftBlank,
  keepBulkChanges,
  move,
  newProduct,
  type Product,
  type ProductMedia,
  type ProductOption,
  settleOptions,
  slugify,
  variantMatrix,
  variantsMatchOptions,
} from "./product-form.ts";

const color: ProductOption = {
  code: "color",
  name_i18n: { cs: "Barva" },
  values: [
    { code: "red", name_i18n: { cs: "Červená" } },
    { code: "blue", name_i18n: { cs: "Modrá" } },
  ],
};
const size: ProductOption = {
  code: "size",
  name_i18n: { cs: "Velikost" },
  values: [
    { code: "s", name_i18n: { cs: "S" } },
    { code: "m", name_i18n: { cs: "M" } },
  ],
};

describe("slugify / codify", () => {
  it("folds Czech and Slovak diacritics", () => {
    expect(slugify("Tričko Ľahké — Žluté 100 %")).toBe("tricko-lahke-zlute-100");
    expect(slugify("  --  ")).toBe("");
    expect(codify("Barva látky")).toBe("barva-latky");
  });
});

describe("variantMatrix", () => {
  it("builds every combination with derived SKUs and one default", () => {
    const v = variantMatrix([color, size], [], "ts basic");
    expect(v.map((x) => x.sku)).toEqual([
      "TS-BASIC-RED-S",
      "TS-BASIC-RED-M",
      "TS-BASIC-BLUE-S",
      "TS-BASIC-BLUE-M",
    ]);
    expect(v.filter((x) => x.is_default)).toHaveLength(1);
    expect(v[0]?.option_values).toEqual({ color: "red", size: "s" });
  });

  it("keeps existing variants (id, SKU, EAN) whose combination survives", () => {
    const first = variantMatrix([color], [], "TS");
    const edited = first.map((x, i) => ({
      ...x,
      id: `id-${i}`,
      ean: i === 1 ? "4006381333931" : "",
    }));
    const next = variantMatrix([color, size], edited, "TS");
    expect(next).toHaveLength(4);
    const blue = variantMatrix([color], edited, "TS").find((x) => x.option_values.color === "blue");
    expect(blue?.id).toBe("id-1");
    expect(blue?.ean).toBe("4006381333931");
  });

  const saved = (option_values: Record<string, string>, id: string, is_default = false) => ({
    id,
    sku: `SKU-${id}`,
    ean: "4006381333931",
    weight_g: "250",
    option_values,
    is_default,
  });
  const ids = (list: { id?: string; option_values: Record<string, string> }[]) =>
    list.map((v) => [Object.values(v.option_values).join("/"), v.id]);

  it("the only variant becomes the first size, with its id, SKU, EAN and weight", () => {
    const next = variantMatrix([size], [saved({}, "one", true)], "TS");
    expect(next).toEqual([
      saved({ size: "s" }, "one", true),
      expect.objectContaining({ sku: "TS-M", is_default: false }),
    ]);
    expect(next[1]).not.toHaveProperty("id");
  });

  it("the only variant becomes the size the person picked", () => {
    const next = variantMatrix([size], [saved({}, "one", true)], "TS", 1);
    expect(ids(next)).toEqual([
      ["s", undefined],
      ["m", "one"],
    ]);
    expect(next.filter((v) => v.is_default).map((v) => v.id)).toEqual(["one"]);
  });

  it("a second option keeps every variant as its first combination", () => {
    const sizes = [saved({ size: "s" }, "s", true), saved({ size: "m" }, "m")];
    expect(ids(variantMatrix([size, color], sizes, "TS"))).toEqual([
      ["s/red", "s"],
      ["s/blue", undefined],
      ["m/red", "m"],
      ["m/blue", undefined],
    ]);
  });

  it("removing an option keeps one variant per combination, the default first", () => {
    const four = [
      saved({ color: "red", size: "s" }, "red-s"),
      saved({ color: "red", size: "m" }, "red-m", true),
      saved({ color: "blue", size: "s" }, "blue-s"),
      saved({ color: "blue", size: "m" }, "blue-m"),
    ];
    expect(ids(variantMatrix([color], four, "TS"))).toEqual([
      ["red", "red-m"],
      ["blue", "blue-s"],
    ]);
    expect(ids(variantMatrix([], four, "TS"))).toEqual([["", "red-m"]]);
  });

  it("a removed value never hands its variant to another value", () => {
    const sizes = [saved({ size: "s" }, "s", true), saved({ size: "m" }, "m")];
    const large = { code: "l", name_i18n: { cs: "L" } };
    const smallAndLarge = { ...size, values: [...size.values.slice(0, 1), large] };
    expect(ids(variantMatrix([smallAndLarge], sizes, "TS"))).toEqual([
      ["s", "s"],
      ["l", undefined],
    ]);
  });

  it("gives a product without options exactly one variant", () => {
    const v = variantMatrix([], [], "MUG");
    expect(v).toEqual([{ sku: "MUG", ean: "", weight_g: "", option_values: {}, is_default: true }]);
  });
});

describe("eanValid", () => {
  it("checks GTIN check digits", () => {
    expect(eanValid("4006381333931")).toBe(true);
    expect(eanValid("4006381333932")).toBe(false);
    expect(eanValid("96385074")).toBe(true);
    expect(eanValid("123")).toBe(false);
  });
});

describe("draftToInput", () => {
  it("omits untranslated locales, blank optional fields and empty GPSR parties", () => {
    const d = emptyDraft();
    d.translations.cs = { ...d.translations.cs, name: " Hrnek ", slug: "hrnek" };
    d.warnings.cs = "Horké";
    d.unit_measure = "l";
    d.unit_quantity = "0,33";
    d.variants = [{ sku: "MUG", ean: "", weight_g: "350", option_values: {}, is_default: true }];
    const input = draftToInput(d);
    expect(input.translations).toEqual([
      {
        locale: "cs",
        name: "Hrnek",
        slug: "hrnek",
        short_description: "",
        description_html: "",
        seo_title: null,
        seo_description: null,
      },
    ]);
    expect(input.gpsr).toEqual({
      manufacturer: null,
      eu_responsible_person: null,
      safety_info: {},
      warnings: { cs: "Horké" },
    });
    expect(input.unit_quantity).toBe(0.33);
    expect(input.variants?.[0]).toEqual({
      sku: "MUG",
      ean: null,
      weight_g: 350,
      option_values: {},
      is_default: true,
    });
    expect(input.brand).toBeNull();
  });

  it("sends a typed swatch trimmed and leaves a cleared swatch out", () => {
    const d = emptyDraft();
    d.options = [
      {
        code: "color",
        name_i18n: { cs: "Barva" },
        values: [
          { code: "red", name_i18n: { cs: "Červená" }, swatch: " #C0392B " },
          { code: "blue", name_i18n: { cs: "Modrá" }, swatch: "" },
          { code: "green", name_i18n: { cs: "Zelená" }, swatch: null },
        ],
      },
    ];
    expect(draftToInput(d).options?.[0]?.values).toEqual([
      { code: "red", name_i18n: { cs: "Červená" }, swatch: "#C0392B" },
      { code: "blue", name_i18n: { cs: "Modrá" } },
      { code: "green", name_i18n: { cs: "Zelená" } },
    ]);
  });

  it("round-trips a product", () => {
    const p: Product = {
      id: "p1",
      status: "active",
      brand: "Acme",
      gpsr: {
        manufacturer: { name: "Acme", address: "Praha", email: "a@acme.cz" },
        safety_info: {},
        warnings: {},
      },
      translations: [
        { locale: "sk", name: "Hrnček", slug: "hrncek", description_html: "<p>x</p>" },
      ],
      options: [color],
      variants: [{ id: "v1", sku: "A", option_values: { color: "red" }, is_default: true }],
      category_ids: ["c1"],
      media: [{ asset_id: "a1", alt_i18n: { sk: "foto", de: "Foto", "en-GB": "Photo" } }],
      parameters: [],
      tax_categories: { CZ: "reduced" },
      created_at: "",
      updated_at: "",
    };
    const input = draftToInput(draftFromProduct(p));
    expect(input.translations?.map((t) => t.locale)).toEqual(["sk"]);
    expect(input.variants?.[0]?.id).toBe("v1");
    expect(input.gpsr?.manufacturer?.email).toBe("a@acme.cz");
    expect(input.tax_categories).toEqual({ CZ: "reduced" });
    expect(input.media).toEqual([
      { asset_id: "a1", alt_i18n: { sk: "foto", de: "Foto", "en-GB": "Photo" } },
    ]);
  });
});

describe("draftToInput validation", () => {
  it("drops blank option and value translations", () => {
    const d = emptyDraft();
    d.options = [
      {
        code: "size",
        name_i18n: { cs: "Velikost", en: "" },
        values: [{ code: "s", name_i18n: { cs: "S", sk: " " } }],
      },
    ];
    expect(draftToInput(d).options).toEqual([
      {
        code: "size",
        name_i18n: { cs: "Velikost" },
        values: [{ code: "s", name_i18n: { cs: "S" } }],
      },
    ]);
  });

  it("rejects non-numeric or fractional weights instead of clearing them", () => {
    const d = emptyDraft();
    d.variants = [{ sku: "A", ean: "", weight_g: "abc", option_values: {}, is_default: true }];
    expect(() => draftToInput(d)).toThrow(DraftError);
    d.variants = [{ sku: "A", ean: "", weight_g: "1.5", option_values: {}, is_default: true }];
    expect(() => draftToInput(d)).toThrow("invalid_weight");
    d.unit_measure = "l";
    d.unit_quantity = "x";
    d.variants = [];
    expect(() => draftToInput(d)).toThrow("invalid_unit");
  });

  it("refuses matrices above the variant limit before building them", () => {
    const many = (code: string): ProductOption => ({
      code,
      name_i18n: { cs: code },
      values: Array.from({ length: 10 }, (_, i) => ({ code: `v${i}`, name_i18n: { cs: `${i}` } })),
    });
    expect(() => variantMatrix([many("a"), many("b"), many("c")], [], "X")).toThrow(
      "too_many_variants",
    );
    expect(variantMatrix([many("a"), many("b")], [], "X")).toHaveLength(100);
  });
});

describe("move", () => {
  it("moves and clamps", () => {
    expect(move([1, 2, 3], 0, 1)).toEqual([2, 1, 3]);
    expect(move([1, 2, 3], 2, 1)).toEqual([1, 2, 3]);
    expect(move([1, 2, 3], 2, -2)).toEqual([3, 1, 2]);
  });
});

describe("settleOptions", () => {
  it("leaves the code of a value a variant uses", () => {
    const options: ProductOption[] = [
      {
        code: "size",
        name_i18n: { cs: "Velikost" },
        values: [
          { code: "v1", name_i18n: { cs: "Malá" } },
          { code: "v2", name_i18n: { cs: "Velká" } },
        ],
      },
    ];
    const used = [
      { sku: "A", ean: "", weight_g: "", option_values: { size: "v1" }, is_default: true },
    ];
    const settled = settleOptions(options, () => "renamed", used);
    expect(settled[0]?.values.map((v) => v.code)).toEqual(["v1", "renamed"]);
  });

  it("renames placeholder value codes and keeps every other value field", () => {
    const options: ProductOption[] = [
      {
        code: "color",
        name_i18n: { cs: " Barva ", sk: "" },
        values: [
          { code: "v1", name_i18n: { cs: "Zelená", sk: "" }, swatch: "#2f4f3c" },
          { code: "red", name_i18n: { cs: "Červená" }, swatch: "#c0392b" },
        ],
      },
    ];
    expect(settleOptions(options, (v) => (v.code === "v1" ? "zelena" : v.code))).toEqual([
      {
        code: "color",
        name_i18n: { cs: "Barva" },
        values: [
          { code: "zelena", name_i18n: { cs: "Zelená" }, swatch: "#2f4f3c" },
          { code: "red", name_i18n: { cs: "Červená" }, swatch: "#c0392b" },
        ],
      },
    ]);
  });

  it("picks codes from the names as typed, before blank names are dropped", () => {
    const options: ProductOption[] = [
      {
        code: "color",
        name_i18n: { cs: "Barva" },
        values: [{ code: "v1", name_i18n: { cs: " ", sk: "Modrá" } }],
      },
    ];
    const typed = settleOptions(options, (v) => Object.keys(v.name_i18n).join("+"));
    expect(typed[0]?.values).toEqual([{ code: "cs+sk", name_i18n: { sk: "Modrá" } }]);
  });
});

describe("keepBulkChanges", () => {
  const loaded = () => {
    const d = emptyDraft();
    d.brand = "Lnen";
    d.translations.cs = { ...d.translations.cs, name: "Tričko", seo_title: "Staré SEO" };
    d.category_ids = ["shirts", "sale"];
    d.parameters = [
      { parameter_id: "material", value: "cotton" },
      { parameter_id: "fit", value: "slim" },
    ];
    return d;
  };

  it("takes over what a bulk change wrote into fields the person left alone", () => {
    const before = loaded();
    before.translations.sk.name = "Tričko SK";
    const stored: typeof before = JSON.parse(JSON.stringify(before));
    stored.brand = "Nová značka";
    stored.status = "archived";
    stored.translations.cs.seo_title = "Nové SEO";
    stored.translations.sk.seo_description = "Popis SK";
    const mine: typeof before = JSON.parse(JSON.stringify(before));
    mine.translations.cs.name = "Tričko Basic";
    const saved = keepBulkChanges(before, mine, stored);
    expect(saved.brand).toBe("Nová značka");
    expect(saved.status).toBe("archived");
    expect(saved.translations.sk.seo_description).toBe("Popis SK");
    expect(saved.translations.cs).toMatchObject({ name: "Tričko Basic", seo_title: "Nové SEO" });
  });

  it("saves a field the person edited as they typed it", () => {
    const stored = loaded();
    stored.brand = "Nová značka";
    const mine = loaded();
    mine.brand = "";
    expect(keepBulkChanges(loaded(), mine, stored).brand).toBe("");
  });

  it("combines added and removed categories and parameters", () => {
    const stored = loaded();
    stored.category_ids = ["shirts", "new"];
    stored.parameters = [
      { parameter_id: "material", value: "linen" },
      { parameter_id: "fit", value: "slim" },
      { parameter_id: "season", value: "summer" },
    ];
    const mine = loaded();
    mine.category_ids = ["sale", "gifts"];
    mine.parameters = [{ parameter_id: "material", value: "cotton" }];
    const saved = keepBulkChanges(loaded(), mine, stored);
    expect(saved.category_ids).toEqual(["gifts", "new"]);
    expect(saved.parameters).toEqual([
      { parameter_id: "material", value: "linen" },
      { parameter_id: "season", value: "summer" },
    ]);
  });

  it("combines two languages of one parameter", () => {
    const text = (value: Record<string, string>) => {
      const d = loaded();
      d.parameters = [{ parameter_id: "care", value }];
      return d;
    };
    const saved = keepBulkChanges(
      text({ cs: "Prát", sk: "Prať" }),
      text({ cs: "Prát na 30", sk: "Prať" }),
      text({ cs: "Prát", sk: "Prať na 40" }),
    );
    expect(saved.parameters[0]?.value).toEqual({ cs: "Prát na 30", sk: "Prať na 40" });
    const added = keepBulkChanges(loaded(), text({ cs: "Prát" }), text({ sk: "Prať" }));
    expect(added.parameters).toEqual([{ parameter_id: "care", value: { cs: "Prát", sk: "Prať" } }]);
  });

  it("changes nothing when nothing was changed elsewhere, not even the order", () => {
    const mine = loaded();
    mine.parameters.unshift({ parameter_id: "fit", value: "wide", variant_sku: "S" });
    expect(keepBulkChanges(loaded(), mine, loaded())).toEqual(mine);
  });

  it("keeps the texts of a language that was removed elsewhere", () => {
    const before = loaded();
    before.translations.sk = { ...before.translations.sk, name: "Tričko", short_description: "SK" };
    const mine: typeof before = JSON.parse(JSON.stringify(before));
    mine.translations.sk.seo_title = "Moje SEO";
    expect(keepBulkChanges(before, mine, loaded()).translations.sk).toEqual(mine.translations.sk);
  });

  it("leaves what a bulk change never writes as the person has it", () => {
    const stored = loaded();
    stored.translations.cs.name = "Jiný název";
    stored.unit_measure = "pcs" as never;
    stored.variants = variantMatrix([], [], "OTHER");
    stored.parameters.push({ parameter_id: "fit", value: "wide", variant_sku: "OTHER" });
    const mine = loaded();
    mine.unit_quantity = "0.75";
    const saved = keepBulkChanges(loaded(), mine, stored);
    expect(saved.translations.cs.name).toBe("Tričko");
    expect(saved.unit_measure).toBe("");
    expect(saved.unit_quantity).toBe("0.75");
    expect(saved.variants).toEqual(mine.variants);
    expect(saved.parameters).toEqual(mine.parameters);
  });
});

describe("fillAltTextsLeftBlank", () => {
  const loaded: ProductMedia[] = [
    { asset_id: "a1", alt_i18n: { cs: "Tričko" } },
    { asset_id: "a2", alt_i18n: { cs: "Mikina", sk: "Mikina" } },
  ];
  const stored: ProductMedia[] = [
    { asset_id: "a1", alt_i18n: { cs: "Tričko", sk: "AI sk", en: "AI en" } },
    { asset_id: "a2", alt_i18n: { cs: "Mikina", sk: "Mikina" } },
  ];

  it("fills alt texts written since the form loaded into fields that are still empty", () => {
    const draft: ProductMedia[] = [
      { asset_id: "a1", alt_i18n: { cs: "Tričko", sk: " " } },
      { asset_id: "a2", alt_i18n: { cs: "Mikina", sk: "Mikina" } },
    ];
    expect(fillAltTextsLeftBlank(draft, loaded, stored)).toEqual([
      { asset_id: "a1", alt_i18n: { cs: "Tričko", sk: "AI sk", en: "AI en" } },
      { asset_id: "a2", alt_i18n: { cs: "Mikina", sk: "Mikina" } },
    ]);
  });

  it("keeps the merchant's own text and a text the merchant cleared", () => {
    const draft: ProductMedia[] = [
      { asset_id: "a1", alt_i18n: { cs: "Tričko", sk: "Moje" } },
      { asset_id: "a2", alt_i18n: { cs: "Mikina", sk: "" } },
    ];
    expect(fillAltTextsLeftBlank(draft, loaded, stored)).toEqual([
      { asset_id: "a1", alt_i18n: { cs: "Tričko", sk: "Moje", en: "AI en" } },
      { asset_id: "a2", alt_i18n: { cs: "Mikina", sk: "" } },
    ]);
  });
});

describe("altTextLocales", () => {
  it("lists the admin content locales when no market adds one", () => {
    expect(altTextLocales([], {})).toEqual(["cs", "sk", "en"]);
  });

  it("adds every market locale and every locale the alt texts already have", () => {
    expect(altTextLocales(["en-GB", "cs", "de"], { fr: "Photo", cs: "Foto" })).toEqual([
      "cs",
      "sk",
      "en",
      "de",
      "en-GB",
      "fr",
    ]);
  });

  it("lists a locale once when markets share it", () => {
    expect(altTextLocales(["de", "de", "pl"], { de: "Foto" })).toEqual([
      "cs",
      "sk",
      "en",
      "de",
      "pl",
    ]);
  });
});

describe("errorPart", () => {
  it("names the part of the editor that holds the refused field", () => {
    expect(errorPart("invalid_gpsr")).toBe("compliance");
    expect(errorPart("slug_taken")).toBe("seo");
    expect(errorPart("invalid_unit")).toBe("pricing");
    expect(errorPart("invalid_parameter_value")).toBe("parameters");
    expect(errorPart("invalid_category_path")).toBe("feeds");
    expect(errorPart("sku_taken")).toBe("variants");
    expect(errorPart("internal_error")).toBeUndefined();
  });
});

describe("variantsMatchOptions", () => {
  const variants = variantMatrix([color, size], [], "TS");

  it("holds after the variants were made from the options, and when some were removed", () => {
    expect(variantsMatchOptions([color, size], variants)).toBe(true);
    expect(variantsMatchOptions([color, size], variants.slice(0, 3))).toBe(true);
    expect(variantsMatchOptions([], variantMatrix([], [], "TS"))).toBe(true);
  });

  it("fails for a value without a variant and for a variant with a removed value or option", () => {
    const xl = { code: "xl", name_i18n: { cs: "XL" } };
    expect(variantsMatchOptions([color, { ...size, values: [...size.values, xl] }], variants)).toBe(
      false,
    );
    expect(
      variantsMatchOptions([color, { ...size, values: size.values.slice(0, 1) }], variants),
    ).toBe(false);
    expect(variantsMatchOptions([color], variants)).toBe(false);
    expect(variantsMatchOptions([color], variantMatrix([], [], "TS"))).toBe(false);
  });
});

describe("the URL slug", () => {
  it("is made from the name when the field was left empty", () => {
    const draft = emptyDraft();
    draft.translations.cs.name = "Taška na jógu";
    draft.translations.sk.name = "Taška";
    draft.translations.sk.slug = "moja-taska";
    expect(draftToInput(draft).translations.map((x) => x.slug)).toEqual([
      "taska-na-jogu",
      "moja-taska",
    ]);
  });
});

describe("newProduct", () => {
  const fields = {
    name: " Taška na jógu ",
    locale: "sk" as const,
    status: "active" as const,
    media: [{ asset_id: "a1", alt_i18n: {} }],
    category_ids: ["c1"],
  };

  it("is a product with one variant that can be sold", () => {
    const input = newProduct(fields, 1);
    expect(input.status).toBe("active");
    expect(input.translations).toEqual([
      expect.objectContaining({ locale: "sk", name: "Taška na jógu", slug: "taska-na-jogu" }),
    ]);
    expect(input.variants).toEqual([
      expect.objectContaining({ sku: "TASKA-NA-JOGU", option_values: {}, is_default: true }),
    ]);
    expect(input.media).toEqual([{ asset_id: "a1", alt_i18n: {} }]);
    expect(input.category_ids).toEqual(["c1"]);
  });

  it("numbers the address and the SKU when they are taken", () => {
    const input = newProduct(fields, 3);
    expect(input.translations[0]?.slug).toBe("taska-na-jogu-3");
    expect(input.variants?.[0]?.sku).toBe("TASKA-NA-JOGU-3");
  });

  it("stays valid for long names and names without Latin letters", () => {
    const long = newProduct({ ...fields, name: "Tričko s dlouhým rukávem ".repeat(12) }, 12);
    expect(long.translations[0]?.slug).toMatch(/^[a-z0-9]+(-[a-z0-9]+)*-12$/);
    expect(long.translations[0]?.slug.length).toBeLessThanOrEqual(200);
    expect(long.variants?.[0]?.sku).toMatch(/^[A-Z0-9]+(-[A-Z0-9]+)*-12$/);
    const other = newProduct({ ...fields, name: "日本" }, 1);
    expect(other.translations[0]?.slug).toBe("product");
    expect(other.variants?.[0]?.sku).toBe("PRODUCT");
  });
});

describe("changedParts", () => {
  const saved = () => {
    const d = emptyDraft();
    d.translations.cs.name = "Taška";
    d.media = [{ asset_id: "a", alt_i18n: { cs: "Taška" } }];
    d.variants = variantMatrix([], [], "T");
    return d;
  };

  it("is empty for the same content, whatever the order of keys and blank entries", () => {
    const draft = saved();
    draft.media = [{ alt_i18n: { sk: "", cs: "Taška" }, asset_id: "a", variant_sku: null }];
    draft.tax_categories = {};
    expect(changedParts(saved(), draft)).toEqual([]);
  });

  it("names each part that differs once, in the order of the page", () => {
    const draft = saved();
    draft.brand = "Lnen";
    draft.translations.en.name = "Bag";
    draft.translations.cs.seo_title = "Taška na jógu";
    draft.media = [];
    draft.status = "active";
    draft.warnings.cs = "Pozor";
    draft.manufacturer.name = "Lnen";
    draft.unit_measure = "kg";
    draft.google_category = "Bags";
    draft.category_ids = ["c1"];
    draft.parameters = [{ parameter_id: "p", value: true }];
    draft.variants = variantMatrix([size], draft.variants, "T");
    expect(changedParts(saved(), draft)).toEqual([
      "texts",
      "media",
      "variants",
      "status",
      "categories",
      "brand",
      "parameters",
      "pricing",
      "compliance",
      "feeds",
    ]);
  });
});
