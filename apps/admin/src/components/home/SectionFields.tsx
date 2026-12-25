import {
  Checkbox,
  errorClass,
  hintClass,
  labelClass,
  Radio,
  SelectField,
  Tabs,
  TextField,
} from "@platform/ui";
import {
  createMemo,
  createSignal,
  createUniqueId,
  For,
  type JSX,
  Match,
  Show,
  Switch,
} from "solid-js";
import { contentLocales, languageName, t } from "../../i18n/index.ts";
import type { Schemas } from "../../lib/api.ts";
import {
  emptyShows,
  type HeroForm,
  MAX_CATEGORIES,
  MAX_PARAGRAPHS,
  MAX_PRODUCTS,
  type PictureForm,
  type SectionForm,
  TEXT_LIMITS,
  type Texts,
  textLength,
  toggleMarket,
} from "../../lib/home-page.ts";
import { categoryOptions, useCategoryTree, useCollections } from "../../lib/queries.ts";
import { ContentAsset } from "../ContentAsset.tsx";
import { ProductPicker } from "../ProductPicker.tsx";

const sameList = (a: string[], b: string[]) => a.join() === b.join();

const LABELS = {
  title: "homePage.title",
  heading: "homePage.title",
  subtitle: "homePage.subtitle",
  text: "homePage.text",
  cta: "homePage.cta",
  label: "homePage.cta",
  alt: "homePage.alt",
} as const;
type TextName = keyof typeof LABELS;

export type Problem = (field: string, locale?: string) => string | undefined;

interface Shared {
  locales: string[];
  language: string;
  onLanguage: (locale: string) => void;
  problem: Problem;
}

function Group(props: {
  legend: string;
  field: string;
  hint?: string;
  error?: string;
  children: JSX.Element;
}) {
  const id = createUniqueId();
  return (
    <fieldset data-field={props.field} aria-describedby={id} class="flex min-w-0 flex-col gap-2">
      <legend class={`mb-2 ${labelClass}`}>{props.legend}</legend>
      {props.children}
      <div id={id} class="flex flex-col gap-1 empty:hidden">
        <Show when={props.hint}>
          <p class={hintClass}>{props.hint}</p>
        </Show>
        <Show when={props.error}>
          <p class={errorClass}>{props.error}</p>
        </Show>
      </div>
    </fieldset>
  );
}

function Choice<T extends string>(props: {
  legend: string;
  field: string;
  value: string;
  options: readonly { value: T; label: string }[];
  onChange: (value: T) => void;
}) {
  const name = createUniqueId();
  return (
    <Group legend={props.legend} field={props.field}>
      <div class="flex flex-wrap gap-x-6 gap-y-2">
        <For each={props.options}>
          {(o) => (
            <Radio
              name={name}
              label={o.label}
              checked={props.value === o.value}
              onChange={() => props.onChange(o.value)}
            />
          )}
        </For>
      </div>
    </Group>
  );
}

function TextsByLanguage(
  props: Shared & {
    fields: readonly TextName[];
    texts: (field: TextName) => Texts;
    empty?: (field: TextName, locale: string) => string | undefined;
    readOnly?: boolean;
    onChange: (field: TextName, texts: Texts) => void;
  },
) {
  const fields = createMemo<TextName[]>(() => [...props.fields], [], { equals: sameList });
  const locales = createMemo(
    () => [
      ...new Set([...props.locales, ...props.fields.flatMap((f) => Object.keys(props.texts(f)))]),
    ],
    [],
    { equals: sameList },
  );
  const hint = (field: TextName, locale: string) => {
    const shows = emptyShows(props.texts(field), locale);
    if (shows === "other") return t("homePage.otherLanguage");
    return shows && props.empty?.(field, locale);
  };
  const count = (field: TextName, locale: string) =>
    t("homePage.count", {
      used: textLength(props.texts(field)[locale] ?? ""),
      max: TEXT_LIMITS[field] ?? 0,
    });
  const items = createMemo(() =>
    locales().map((locale) => ({
      value: locale,
      label: languageName(locale),
      content: () => (
        <div class="flex min-w-0 flex-col gap-5">
          <For each={fields()}>
            {(field) => (
              <div data-field={field}>
                <TextField
                  label={t(LABELS[field])}
                  description={[
                    hint(field, locale),
                    count(field, locale),
                    field === "text" && t("homePage.tooManyParagraphs", { max: MAX_PARAGRAPHS }),
                  ]
                    .filter(Boolean)
                    .join(" ")}
                  error={props.problem(field, locale)}
                  value={props.texts(field)[locale] ?? ""}
                  onChange={(v) => props.onChange(field, { ...props.texts(field), [locale]: v })}
                  multiline={field === "subtitle" || field === "text"}
                  rows={field === "text" ? 6 : 3}
                  inputClass={field === "subtitle" || field === "text" ? "h-auto!" : undefined}
                  maxLength={field === "alt" ? TEXT_LIMITS.alt : undefined}
                  readOnly={props.readOnly}
                />
              </div>
            )}
          </For>
        </div>
      ),
    })),
  );
  return (
    <Tabs
      label={t("homePage.languages")}
      value={locales().includes(props.language) ? props.language : locales()[0]}
      onChange={props.onLanguage}
      items={items()}
    />
  );
}

function PictureFields(props: {
  picture: PictureForm;
  hint?: string;
  problem: Problem;
  onChange: (patch: Partial<PictureForm>) => void;
}) {
  return (
    <div data-field="image" class="flex min-w-0 flex-col gap-3">
      <ContentAsset
        label={t("homePage.image")}
        value={props.picture.image}
        onChange={(image) => props.onChange({ image })}
      />
      <Show when={props.hint}>
        <p class={hintClass}>{props.hint}</p>
      </Show>
      <Show when={props.problem("image")}>{(text) => <p class={errorClass}>{text()}</p>}</Show>
      <Show when={props.picture.image}>
        <Checkbox
          label={t("homePage.decorative")}
          description={t("homePage.decorativeHint")}
          checked={props.picture.decorative}
          onChange={(decorative) => props.onChange({ decorative })}
        />
      </Show>
    </div>
  );
}

const describes = (p: PictureForm): "alt"[] => (p.image && !p.decorative ? ["alt"] : []);

export function HeroFields(
  props: Shared & {
    hero: HeroForm;
    standard: Schemas["HeroCopy"];
    locked: boolean;
    onChange: (patch: Partial<HeroForm>) => void;
  },
) {
  const [inPicture, setInPicture] = createSignal(false);
  const change = (patch: Partial<HeroForm>) => {
    if (!props.locked) props.onChange(patch);
  };
  const empty = (field: TextName, locale: string) =>
    field === "title" || field === "subtitle" || field === "cta"
      ? t("homePage.standard", { text: props.standard[field]?.[locale] ?? "" })
      : t("homePage.altHint");
  return (
    <div class="flex flex-col gap-6">
      <fieldset
        disabled={props.locked && !inPicture()}
        class="min-w-0"
        onFocusIn={() => setInPicture(true)}
        onFocusOut={() => setInPicture(false)}
      >
        <PictureFields
          picture={props.hero}
          hint={t("homePage.imageHint")}
          problem={props.problem}
          onChange={change}
        />
      </fieldset>
      <TextsByLanguage
        {...props}
        fields={["title", "subtitle", "cta", ...describes(props.hero)]}
        texts={(field) => props.hero[field as keyof HeroForm] as Texts}
        empty={empty}
        readOnly={props.locked}
        onChange={(field, texts) => change({ [field]: texts })}
      />
    </div>
  );
}

export function SectionFields(
  props: Shared & {
    section: SectionForm;
    markets: readonly Schemas["Market"][];
    onChange: (patch: Partial<SectionForm>) => void;
  },
) {
  const s = () => props.section;
  const SectionTexts = (part: { fields: TextName[]; empty?: string }) => (
    <TextsByLanguage
      {...props}
      fields={part.fields}
      texts={(field) => s()[field as keyof SectionForm] as Texts}
      empty={() => part.empty}
      onChange={(field, next) => props.onChange({ [field]: next })}
    />
  );
  return (
    <div class="flex flex-col gap-6">
      <Switch>
        <Match when={s().type === "categories"}>
          <CategoryFields {...props} />
          <SectionTexts fields={["heading"]} empty={t("homePage.ownHeading")} />
        </Match>
        <Match when={s().type === "products"}>
          <ProductFields {...props} />
          <SectionTexts fields={["heading"]} empty={t("homePage.ownHeading")} />
        </Match>
        <Match when={s().type === "for_you"}>
          <p class="text-sm">{t("homePage.forYouHint")}</p>
        </Match>
        <Match when={s().type === "blog"}>
          <p class="text-sm">{t("homePage.blogHint")}</p>
          <SectionTexts fields={["heading"]} empty={t("homePage.ownHeading")} />
        </Match>
        <Match when={s().type === "text_picture"}>
          <PictureFields picture={s()} problem={props.problem} onChange={props.onChange} />
          <Show when={s().image}>
            <Choice
              legend={t("homePage.imageSide")}
              field="image_side"
              value={s().imageSide}
              options={[
                { value: "left", label: t("homePage.left") },
                { value: "right", label: t("homePage.right") },
              ]}
              onChange={(imageSide) => props.onChange({ imageSide })}
            />
          </Show>
          <SectionTexts fields={["heading", "text", ...describes(s()), "label"]} />
          <div data-field="href">
            <TextField
              label={t("homePage.href")}
              description={t("homePage.hrefHint")}
              error={props.problem("href")}
              value={s().href}
              onChange={(href) => props.onChange({ href })}
            />
          </div>
        </Match>
      </Switch>
      <Show when={props.markets.length > 1}>
        <Group
          legend={t("homePage.markets")}
          field="markets"
          hint={t("homePage.marketsHint")}
          error={props.problem("markets")}
        >
          <div class="flex flex-wrap gap-x-6 gap-y-2">
            <For each={props.markets}>
              {(market) => {
                const on = () => s().markets.length === 0 || s().markets.includes(market.id);
                return (
                  <Checkbox
                    label={market.name}
                    checked={on()}
                    disabled={on() && s().markets.length === 1}
                    onChange={(now) => {
                      const all = props.markets.map((m) => m.id);
                      props.onChange({ markets: toggleMarket(s().markets, all, market.id, now) });
                    }}
                  />
                );
              }}
            </For>
          </div>
        </Group>
      </Show>
    </div>
  );
}

interface PartProps {
  section: SectionForm;
  problem: Problem;
  onChange: (patch: Partial<SectionForm>) => void;
}

const toggled = (ids: string[], id: string, on: boolean) =>
  on ? [...ids, id] : ids.filter((x) => x !== id);

function CategoryFields(props: PartProps) {
  const tree = useCategoryTree();
  const labels = createMemo(
    () =>
      new Map(
        categoryOptions(tree.data?.items ?? [], contentLocales()).map((o) => [o.value, o.label]),
      ),
  );
  const ids = () => [
    ...props.section.categoryIds.filter((id) => tree.isSuccess && !labels().has(id)),
    ...labels().keys(),
  ];
  const max = () => MAX_CATEGORIES[props.section.layout === "small" ? "small" : "large"];
  return (
    <>
      <Choice
        legend={t("homePage.layout")}
        field="layout"
        value={props.section.layout}
        options={[
          { value: "large", label: t("homePage.layouts.large") },
          { value: "small", label: t("homePage.layouts.small") },
        ]}
        onChange={(layout) => props.onChange({ layout })}
      />
      <Group
        legend={t("homePage.categories")}
        field="category_ids"
        hint={t("homePage.categoriesHint", { max: max(), used: props.section.categoryIds.length })}
        error={props.problem("category_ids")}
      >
        <ul class="flex max-h-64 flex-col gap-2 overflow-y-auto rounded-md border border-border px-3 py-2 empty:hidden">
          <For each={ids()}>
            {(id) => (
              <li>
                <Checkbox
                  label={labels().get(id) ?? t("homePage.gone")}
                  checked={props.section.categoryIds.includes(id)}
                  onChange={(on) =>
                    props.onChange({ categoryIds: toggled(props.section.categoryIds, id, on) })
                  }
                />
              </li>
            )}
          </For>
        </ul>
      </Group>
    </>
  );
}

function ProductFields(props: PartProps) {
  const tree = useCategoryTree();
  const collections = useCollections();
  const lists = createMemo(() => ({
    category: categoryOptions(tree.data?.items ?? [], contentLocales()),
    collection: (collections.data?.items ?? []).map((c) => ({ value: c.id, label: c.name })),
  }));
  const kinds = () =>
    (["automatic", "first_category", "category", "collection", "picked"] as const).filter(
      (kind) =>
        kind === props.section.source ||
        !(kind === "category" || kind === "collection") ||
        lists()[kind].length > 0,
    );
  const named = () => {
    const { source, sourceId } = props.section;
    if (source !== "category" && source !== "collection") return undefined;
    const options = lists()[source];
    const known = !sourceId || options.some((o) => o.value === sourceId);
    return known ? options : [{ value: sourceId, label: t("homePage.gone") }, ...options];
  };
  return (
    <>
      <Choice
        legend={t("homePage.layout")}
        field="layout"
        value={props.section.layout}
        options={[
          { value: "row", label: t("homePage.layouts.row") },
          { value: "grid", label: t("homePage.layouts.grid") },
        ]}
        onChange={(layout) => props.onChange({ layout })}
      />
      <SelectField
        label={t("homePage.source")}
        value={props.section.source}
        options={kinds().map((kind) => ({ value: kind, label: t(`homePage.sources.${kind}`) }))}
        onChange={(value) => {
          const source = kinds().find((kind) => kind === value) ?? "automatic";
          const list = source === "category" || source === "collection" ? lists()[source] : [];
          props.onChange({ source, sourceId: list[0]?.value ?? "" });
        }}
      />
      <Show when={named()}>
        {(options) => (
          <div data-field="source">
            <SelectField
              label={t(`homePage.sources.${props.section.source}`)}
              value={props.section.sourceId}
              options={options()}
              error={props.problem("source")}
              onChange={(sourceId) => props.onChange({ sourceId })}
            />
          </div>
        )}
      </Show>
      <Show when={props.section.source === "picked"}>
        <Group
          legend={t("homePage.sources.picked")}
          field="product_ids"
          hint={t("homePage.productsHint", {
            max: MAX_PRODUCTS,
            used: props.section.productIds.length,
          })}
          error={props.problem("product_ids")}
        >
          <ProductPicker
            value={props.section.productIds}
            onChange={(productIds) => props.onChange({ productIds })}
          />
        </Group>
      </Show>
    </>
  );
}
