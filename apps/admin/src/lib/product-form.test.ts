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
  keepTyped,
  move,
  newKey,
  newProduct,
  type OptionDraft,
  type Product,
  type ProductDraft,
  type ProductMedia,
  removedVariants,
  slugify,
  type VariantDraft,
  variantMatrix,
  variantsMatchOptions,
  withVariants,
} from "./product-form.ts";

const names = (cs: string) => ({ name_i18n: { cs } });
const color: OptionDraft = {
  key: "color",
  ...names("Barva"),
  values: [
    { key: "red", ...names("Červená") },
    { key: "blue", ...names("Modrá") },
  ],
};
const size: OptionDraft = {
  key: "size",
  ...names("Velikost"),
  values: [
    { key: "s", ...names("S") },
    { key: "m", ...names("M") },
  ],
};
const variant = (key: string, values: Record<string, string>, is_default = false) => ({
  key,
  sku: `SKU-${key}`,
  ean: "4006381333931",
  weight_g: "250",
  values,
  is_default,
});

describe("slugify / codify", () => {
  it("folds Czech and Slovak diacritics", () => {
    expect(slugify("Tričko Ľahké — Žluté 100 %")).toBe("tricko-lahke-zlute-100");
    expect(slugify("  --  ")).toBe("");
    expect(codify("Barva látky")).toBe("barva-latky");
  });
});

describe("variantMatrix", () => {
  it("builds every combination, with one default", () => {
    const made = variantMatrix([color, size], []);
    expect(made.map((v) => v.values)).toEqual([
      { color: "red", size: "s" },
      { color: "red", size: "m" },
      { color: "blue", size: "s" },
      { color: "blue", size: "m" },
    ]);
    expect(made.map((v) => v.is_default)).toEqual([true, false, false, false]);
    expect(new Set(made.map((v) => v.key)).size).toBe(4);
  });

  it("keeps existing variants (id, SKU, EAN) whose combination survives", () => {
    const [red, blue] = [variant("a", { color: "red" }, true), variant("b", { color: "blue" })];
    expect(variantMatrix([color], [blue, red])).toEqual([red, blue]);
    const next = variantMatrix([color, size], [red, blue]);
    expect(next).toHaveLength(4);
    expect(next[2]).toEqual({ ...blue, values: { color: "blue", size: "s" } });
  });

  it("the only variant becomes the first size, with its id, SKU, EAN and weight", () => {
    const one = variant("one", {}, true);
    const [small, medium] = variantMatrix([size], [one]);
    expect(small).toEqual({ ...one, values: { size: "s" } });
    expect(medium).toMatchObject({ sku: "", ean: "", weight_g: "", is_default: false });
  });

  it("gives a product without options exactly one variant", () => {
    expect(variantMatrix([], [])).toEqual([
      { key: expect.any(String), sku: "", ean: "", weight_g: "", values: {}, is_default: true },
    ]);
  });

  it("refuses matrices above the variant limit before building them", () => {
    const many = (key: string): OptionDraft => ({
      key,
      ...names(key),
      values: Array.from({ length: 10 }, (_, i) => ({ key: `v${i}`, ...names(`${i}`) })),
    });
    expect(() => variantMatrix([many("a"), many("b"), many("c")], [])).toThrow("too_many_variants");
    expect(variantMatrix([many("a"), many("b")], [])).toHaveLength(100);
  });
});

describe("editing the options of a stored product", () => {
  const stored = (options: Product["options"], variants: Product["variants"]): Product => ({
    id: "p1",
    status: "active",
    gpsr: { safety_info: {}, warnings: {} },
    translations: [{ locale: "cs", name: "Triko", slug: "triko" }],
    options,
    variants,
    category_ids: [],
    media: variants.map((v) => ({ asset_id: `photo of ${v.id}`, variant_sku: v.sku })),
    parameters: [
      { parameter_id: "whole", value: 1 },
      ...variants.map((v) => ({ parameter_id: `fit of ${v.id}`, value: 1, variant_sku: v.sku })),
    ],
    tax_categories: {},
    created_at: "",
    updated_at: "",
  });
  const value = (code: string) => ({ code, ...names(code.toUpperCase()) });
  const option = (code: string, ...values: string[]) => ({
    code,
    ...names(code),
    values: values.map(value),
  });
  const row = (id: string, option_values: Record<string, string>, is_default = false) => ({
    id,
    sku: `SKU-${id}`,
    option_values,
    is_default,
  });
  const plain = stored([], [row("one", {}, true)]);
  const sizes = stored(
    [option("size", "s", "m")],
    [row("S", { size: "s" }, true), row("M", { size: "m" })],
  );
  const grid = stored(
    [option("size", "s", "m"), option("color", "red", "blue")],
    [
      row("S-red", { size: "s", color: "red" }),
      row("S-blue", { size: "s", color: "blue" }),
      row("M-red", { size: "m", color: "red" }, true),
      row("M-blue", { size: "m", color: "blue" }),
    ],
  );

  type Edit = (d: ProductDraft) => void;
  const typedValue = (name: string) => ({ key: newKey(), ...names(name) });
  const addOption =
    (name: string, ...values: string[]): Edit =>
    (d) => {
      d.options.push({ key: newKey(), ...names(name), values: values.map(typedValue) });
    };
  const removeOption =
    (key: string): Edit =>
    (d) => {
      d.options = d.options.filter((o) => o.key !== key);
    };
  const inSize =
    (edit: (values: OptionDraft["values"]) => OptionDraft["values"]): Edit =>
    (d) => {
      const o = d.options.find((x) => x.key === "size") as OptionDraft;
      o.values = edit(o.values);
    };
  const removeM = inSize((values) => values.filter((v) => v.key !== "m"));
  const addValue = (name: string) => inSize((values) => [...values, typedValue(name)]);
  const update =
    (heir?: number): Edit =>
    (d) => {
      Object.assign(d, withVariants(d, variantMatrix(d.options, d.variants, heir)));
    };
  const setSku =
    (key: string, sku: string): Edit =>
    (d) => {
      for (const v of d.variants) if (v.key === key) v.sku = sku;
    };

  const cases: {
    name: string;
    from: Product;
    edits: Edit[];
    saved: [id: string | undefined, sku: string, values: string][];
    removed: string[];
  }[] = [
    {
      name: "add the first option",
      from: plain,
      edits: [addOption("Size", "S", "M"), update()],
      saved: [
        ["one", "SKU-one", "size=s"],
        [undefined, "TRIKO-M", "size=m"],
      ],
      removed: [],
    },
    {
      name: "add the first option, the variant becomes the picked value",
      from: plain,
      edits: [addOption("Size", "S", "M"), update(1)],
      saved: [
        [undefined, "TRIKO-S", "size=s"],
        ["one", "SKU-one", "size=m"],
      ],
      removed: [],
    },
    {
      name: "add a second option",
      from: sizes,
      edits: [addOption("Barva", "Červená", "Modrá"), update()],
      saved: [
        ["S", "SKU-S", "size=s barva=cervena"],
        [undefined, "TRIKO-S-MODRA", "size=s barva=modra"],
        ["M", "SKU-M", "size=m barva=cervena"],
        [undefined, "TRIKO-M-MODRA", "size=m barva=modra"],
      ],
      removed: [],
    },
    {
      name: "two options with the same name, one of them while typing",
      from: sizes,
      edits: [addOption("Size", "EU"), addOption("Size", "EU"), update()],
      saved: [
        ["S", "SKU-S", "size=s size-2=eu size-3=eu"],
        ["M", "SKU-M", "size=m size-2=eu size-3=eu"],
      ],
      removed: [],
    },
    {
      name: "rename a value and an option",
      from: sizes,
      edits: [
        (d) => {
          const o = d.options[0] as OptionDraft;
          o.name_i18n = { cs: "Velikost EU" };
          (o.values[1] as OptionDraft["values"][number]).name_i18n = { cs: "Střední" };
        },
        update(),
      ],
      saved: [
        ["S", "SKU-S", "size=s"],
        ["M", "SKU-M", "size=m"],
      ],
      removed: [],
    },
    {
      name: "reorder the values",
      from: sizes,
      edits: [inSize((values) => values.toReversed()), update()],
      saved: [
        ["M", "SKU-M", "size=m"],
        ["S", "SKU-S", "size=s"],
      ],
      removed: [],
    },
    {
      name: "remove a value",
      from: sizes,
      edits: [removeM, update()],
      saved: [["S", "SKU-S", "size=s"]],
      removed: ["M"],
    },
    {
      name: "remove a value and type it again",
      from: sizes,
      edits: [removeM, addValue("M"), update()],
      saved: [
        ["S", "SKU-S", "size=s"],
        [undefined, "TRIKO-M-2", "size=m-2"],
      ],
      removed: ["M"],
    },
    {
      name: "remove a value and type another one",
      from: sizes,
      edits: [removeM, addValue("L"), update()],
      saved: [
        ["S", "SKU-S", "size=s"],
        [undefined, "TRIKO-L", "size=l"],
      ],
      removed: ["M"],
    },
    {
      name: "remove one of two options: the default variant goes first",
      from: grid,
      edits: [removeOption("size"), update()],
      saved: [
        ["M-red", "SKU-M-red", "color=red"],
        ["S-blue", "SKU-S-blue", "color=blue"],
      ],
      removed: ["S-red", "M-blue"],
    },
    {
      name: "remove the last option",
      from: sizes,
      edits: [removeOption("size"), update()],
      saved: [["S", "SKU-S", ""]],
      removed: ["M"],
    },
    {
      name: "remove the last option, another variant stays",
      from: sizes,
      edits: [removeOption("size"), update(1)],
      saved: [["M", "SKU-M", ""]],
      removed: ["S"],
    },
    {
      name: "take back the first option before saving: the stored variant stays",
      from: plain,
      edits: [
        addOption("Size", "S", "M"),
        update(),
        (d) => {
          for (const v of d.variants) v.is_default = v.key !== "one";
          d.options = [];
        },
        update(),
      ],
      saved: [["one", "SKU-one", ""]],
      removed: [],
    },
    {
      name: "replace the option by another one",
      from: sizes,
      edits: [removeOption("size"), addOption("Barva", "Červená", "Modrá"), update()],
      saved: [
        ["S", "SKU-S", "barva=cervena"],
        [undefined, "TRIKO-MODRA", "barva=modra"],
      ],
      removed: ["M"],
    },
    {
      name: "empty the SKU of one variant and remove another",
      from: sizes,
      edits: [setSku("S", " "), removeM, update()],
      saved: [["S", "TRIKO-S", "size=s"]],
      removed: ["M"],
    },
    {
      name: "a kept SKU equals the one a new variant would get",
      from: sizes,
      edits: [setSku("M", "TRIKO-L"), addValue("L"), addValue("L"), update()],
      saved: [
        ["S", "SKU-S", "size=s"],
        ["M", "TRIKO-L", "size=m"],
        [undefined, "TRIKO-L-2", "size=l"],
        [undefined, "TRIKO-L-2-2", "size=l-2"],
      ],
      removed: [],
    },
  ];

  it.each(cases)("$name", ({ from, edits, saved, removed }) => {
    const before = draftFromProduct(from);
    const draft: ProductDraft = structuredClone(before);
    for (const edit of edits) edit(draft);
    const input = draftToInput(draft, from);

    expect(
      input.variants?.map((v) => [
        v.id,
        v.sku,
        Object.entries(v.option_values ?? {})
          .map(([o, x]) => `${o}=${x}`)
          .join(" "),
      ]),
    ).toEqual(saved);
    const sku = (id: string) => saved.find(([kept]) => kept === id)?.[1];
    const all = from.variants.map((v) => v.id);
    expect(input.media?.map((m) => [m.asset_id, m.variant_sku ?? undefined])).toEqual(
      all.map((id) => [`photo of ${id}`, sku(id)]),
    );
    expect(input.parameters?.map((p) => [p.parameter_id, p.variant_sku ?? undefined])).toEqual([
      ["whole", undefined],
      ...all.filter((id) => !removed.includes(id)).map((id) => [`fit of ${id}`, sku(id)]),
    ]);
    expect(removedVariants(before, draft.variants)).toEqual(
      removed.map((key) => ({ key, pictures: 1, parameters: [`fit of ${key}`] })),
    );
  });

  it("keeps the codes that are stored and the ones of removed values apart from new ones", () => {
    const draft = draftFromProduct(sizes);
    removeM(draft);
    addValue("M")(draft);
    addValue("")(draft);
    update()(draft);
    const codes = draftToInput(draft, sizes).options?.[0]?.values.map((v) => v.code);
    expect(codes).toEqual(["s", "m-2", "value"]);
  });

  it("names what a variant has that was never saved, and nothing when it has nothing", () => {
    const draft = draftFromProduct(sizes);
    addValue("L")(draft);
    update()(draft);
    const added = draft.variants[2]?.key as string;
    const kept = draft.variants.slice(0, 2);
    expect(removedVariants(draft, kept)).toEqual([]);
    draft.parameters.push({ parameter_id: "care", value: 1, variant: added });
    expect(removedVariants(draft, kept)).toEqual([
      { key: added, pictures: 0, parameters: ["care"] },
    ]);
  });

  it("what was typed while a save ran stays, with the ids the save gave", () => {
    const sent = draftFromProduct(sizes);
    addOption("Barva", "Červená")(sent);
    addValue("L")(sent);
    update()(sent);
    const added = sent.variants[2]?.key as string;
    sent.parameters.push({ parameter_id: "care", value: 1, variant: added });
    const input = draftToInput(sent, sizes);
    const answer: Product = {
      ...sizes,
      options: input.options as Product["options"],
      variants: (input.variants ?? []).map((v) => ({
        ...v,
        id: v.id ?? "L",
      })) as Product["variants"],
      media: input.media as Product["media"],
      parameters: input.parameters as Product["parameters"],
    };
    expect(keepTyped(sent, structuredClone(sent), answer)).toEqual(draftFromProduct(answer));

    const typedOn = structuredClone(sent);
    typedOn.brand = "Lnen";
    (typedOn.variants[2] as VariantDraft).ean = "4006381333931";
    typedOn.options[0]?.values.push(typedValue("XL"));
    const next = keepTyped(sent, typedOn, answer);
    expect(next.brand).toBe("Lnen");
    expect(next.variants[2]).toMatchObject({
      key: "L",
      sku: "TRIKO-L-CERVENA",
      ean: "4006381333931",
      values: { size: "l", barva: "cervena" },
    });
    expect(next.parameters.at(-1)).toMatchObject({ parameter_id: "care", variant: "L" });
    expect(next.options.map((o) => o.key)).toEqual(["size", "barva"]);
    expect(next.options[0]?.values.slice(0, 3).map((v) => v.key)).toEqual(["s", "m", "l"]);
    expect(changedParts(draftFromProduct(answer), next)).toEqual(["variants", "brand"]);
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
    d.variants = [{ ...variant("new:1", {}, true), sku: "MUG", ean: "", weight_g: "350" }];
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
        key: "color",
        ...names("Barva"),
        values: [
          { key: "red", ...names("Červená"), swatch: " #C0392B " },
          { key: "blue", ...names("Modrá"), swatch: "" },
          { key: "green", ...names("Zelená"), swatch: null },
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
      options: [
        {
          code: "color",
          name_i18n: { cs: "Barva" },
          values: [{ code: "red", name_i18n: { cs: "Červená" }, swatch: "#c0392b" }],
        },
      ],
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
    expect(input.options).toEqual(p.options);
    expect(input.variants).toEqual([{ ...p.variants[0], ean: null, weight_g: null }]);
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
        key: "size",
        name_i18n: { cs: "Velikost", en: "" },
        values: [{ key: "s", name_i18n: { cs: "S", sk: " " } }],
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
    d.variants = [{ ...variant("a", {}, true), weight_g: "abc" }];
    expect(() => draftToInput(d)).toThrow(DraftError);
    d.variants = [{ ...variant("a", {}, true), weight_g: "1.5" }];
    expect(() => draftToInput(d)).toThrow("invalid_weight");
    d.unit_measure = "l";
    d.unit_quantity = "x";
    d.variants = [];
    expect(() => draftToInput(d)).toThrow("invalid_unit");
  });
});

describe("move", () => {
  it("moves and clamps", () => {
    expect(move([1, 2, 3], 0, 1)).toEqual([2, 1, 3]);
    expect(move([1, 2, 3], 2, 1)).toEqual([1, 2, 3]);
    expect(move([1, 2, 3], 2, -2)).toEqual([3, 1, 2]);
  });
});

describe("the codes of new options and values", () => {
  const codes = (options: OptionDraft[]) =>
    draftToInput({ ...emptyDraft(), options }).options?.map((o) => [
      o.code,
      ...o.values.map((v) => v.code),
    ]);

  it("come from the first name that is filled, and the colour stays", () => {
    const options: OptionDraft[] = [
      {
        key: newKey(),
        name_i18n: { cs: " Barva látky ", sk: "" },
        values: [
          { key: newKey(), name_i18n: { cs: " ", sk: "Zelená" }, swatch: "#2f4f3c" },
          { key: newKey(), name_i18n: { en: "Red" } },
        ],
      },
    ];
    expect(codes(options)).toEqual([["barva-latky", "zelena", "red"]]);
    const sent = draftToInput({ ...emptyDraft(), options }).options?.[0]?.values[0];
    expect(sent).toEqual({ code: "zelena", name_i18n: { sk: "Zelená" }, swatch: "#2f4f3c" });
  });

  it("stay valid and unique for long names and names without Latin letters", () => {
    const long = "Velmi dlouhý název hodnoty ".repeat(4);
    const values = [long, long, "日本", "東京"].map((x) => ({ key: newKey(), ...names(x) }));
    const [found] = codes([{ key: newKey(), ...names("日本"), values }]) ?? [];
    expect(new Set(found?.slice(1)).size).toBe(4);
    for (const code of found ?? []) expect(code).toMatch(/^[a-z0-9][a-z0-9_-]{0,63}$/);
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
    mine.parameters.unshift({ parameter_id: "fit", value: "wide", variant: "S" });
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
    stored.variants = variantMatrix([], []);
    stored.parameters.push({ parameter_id: "fit", value: "wide", variant: "OTHER" });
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
  const variants = variantMatrix([color, size], []);

  it("holds after the variants were made from the options, and when some were removed", () => {
    expect(variantsMatchOptions([color, size], variants)).toBe(true);
    expect(variantsMatchOptions([color, size], variants.slice(0, 3))).toBe(true);
    expect(variantsMatchOptions([], variantMatrix([], []))).toBe(true);
  });

  it("fails for a value without a variant and for a variant with a removed value or option", () => {
    const xl = { key: "xl", ...names("XL") };
    expect(variantsMatchOptions([color, { ...size, values: [...size.values, xl] }], variants)).toBe(
      false,
    );
    expect(
      variantsMatchOptions([color, { ...size, values: size.values.slice(0, 1) }], variants),
    ).toBe(false);
    expect(variantsMatchOptions([color], variants)).toBe(false);
    expect(variantsMatchOptions([color], variantMatrix([], []))).toBe(false);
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
    d.variants = [variant("one", {}, true)];
    return d;
  };

  it("is empty for the same content, whatever the order of keys and blank entries", () => {
    const draft = saved();
    draft.media = [{ alt_i18n: { sk: "", cs: "Taška" }, asset_id: "a", variant: null }];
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
    draft.variants = variantMatrix([size], draft.variants);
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
