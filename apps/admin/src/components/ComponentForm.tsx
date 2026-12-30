import {
  Button,
  Checkbox,
  errorClass,
  hintClass,
  Icon,
  SelectField,
  Tabs,
  TextField,
} from "@platform/ui";
import { createEffect, createMemo, createSignal, Index, Match, on, Show, Switch } from "solid-js";
import { contentLocales, languageName, locale, t } from "../i18n/index.ts";
import {
  buttonOf,
  idsOf,
  isBlank,
  itemsOf,
  LIMITS,
  pictureOf,
  type Setting,
  shownText,
  textOf,
  textPlaces,
  textsOf,
  titleOf,
  type Values,
} from "../lib/component-form.ts";
import { moveItem, removeItem } from "../lib/content-form.ts";
import { emptyShows, type Texts, textLength } from "../lib/home-page.ts";
import { categoryOptions, useCategoryTree } from "../lib/queries.ts";
import { ContentAsset } from "./ContentAsset.tsx";
import { Choice, Group } from "./FieldParts.tsx";
import { ProductPicker } from "./ProductPicker.tsx";
import { RichText } from "./RichText.tsx";

export interface ComponentFormProps {
  settings: readonly Setting[];
  values: Values;
  onChange: (values: Values) => void;
  /** The languages of the shop; one tab each. */
  locales: readonly string[];
  language: string;
  onLanguage: (locale: string) => void;
  /** What is wrong at a place (`logos.2.link`) in a language. */
  problem: (place: string, locale?: string) => string | undefined;
  /** The place to open, when it is inside an item of a list. */
  reveal?: string | undefined;
}

/** A form for the values of `settings`, whatever they belong to. */
export function ComponentForm(props: ComponentFormProps) {
  const hasTexts = createMemo(
    () => textPlaces(props.settings, props.values).length > 0 || mayHaveTexts(props.settings),
  );
  const fields = () => <Fields {...props} at="" />;
  return (
    <Show when={hasTexts() && props.locales.length > 1} fallback={fields()}>
      <Tabs
        label={t("homePage.languages")}
        value={props.language}
        onChange={props.onLanguage}
        items={props.locales.map((l) => ({ value: l, label: languageName(l) }))}
        panel={fields}
      />
    </Show>
  );
}

const mayHaveTexts = (settings: readonly Setting[]): boolean =>
  settings.some(
    (s) =>
      ["text", "multiline", "rich_text", "image", "button"].includes(s.type) ||
      (s.type === "list" && mayHaveTexts(s.item)),
  );

type FieldsProps = ComponentFormProps & { at: string };

function Fields(props: FieldsProps) {
  return (
    <div class="flex min-w-0 flex-col gap-6">
      <Index each={props.settings}>
        {(setting) => (
          <Field
            {...props}
            setting={setting()}
            place={`${props.at}${setting().id}`}
            value={props.values[setting().id]}
            onValue={(value) => props.onChange({ ...props.values, [setting().id]: value })}
          />
        )}
      </Index>
    </div>
  );
}

interface FieldProps extends FieldsProps {
  setting: Setting;
  place: string;
  value: unknown;
  onValue: (value: unknown) => void;
}
type Of<T extends Setting["type"]> = Extract<Setting, { type: T }>;

function Field(props: FieldProps) {
  const label = () => shownText(props.setting.label, locale());
  const needed = () =>
    props.setting.required && isBlank(props.value)
      ? t(props.at ? "components.neededInItem" : "components.needed")
      : undefined;
  const error = () => props.problem(props.place);
  const is = <T extends Setting["type"]>(...types: T[]) =>
    types.some((type) => type === props.setting.type) && (props.setting as Of<T>);
  return (
    <Switch>
      <Match when={is("text", "multiline")}>
        {(s) => (
          <TextIn
            {...props}
            label={label()}
            texts={textsOf(props.value)}
            max={s().max}
            multiline={s().type === "multiline"}
            hint={[needed(), s().type === "multiline" && t("components.lines")]}
            onTexts={props.onValue}
          />
        )}
      </Match>
      <Match when={is("rich_text")}>
        <div data-field={props.place} class="flex flex-col gap-2">
          <RichText
            label={label()}
            value={textsOf(props.value)[props.language] ?? ""}
            onChange={(html) => {
              const texts = textsOf(props.value);
              if ((texts[props.language] ?? "") !== html)
                props.onValue({ ...texts, [props.language]: html });
            }}
          />
          <Show when={needed()}>{(text) => <p class={hintClass}>{text()}</p>}</Show>
          <Show when={props.problem(props.place, props.language)}>
            {(text) => <p class={errorClass}>{text()}</p>}
          </Show>
        </div>
      </Match>
      <Match when={is("image")}>
        <PictureField {...props} label={label()} hint={needed()} error={error()} />
      </Match>
      <Match when={is("url")}>
        <div data-field={props.place}>
          <TextField
            label={label()}
            description={[needed(), t("components.linkHint")].filter(Boolean).join(" ")}
            error={error()}
            value={textOf(props.value)}
            onChange={props.onValue}
          />
        </div>
      </Match>
      <Match when={is("button")}>
        <ButtonField {...props} label={label()} hint={needed()} />
      </Match>
      <Match when={is("select")}>
        {(s) => {
          const options = () =>
            s().options.map((o) => ({ value: o.value, label: shownText(o.label, locale()) }));
          const chosen = () =>
            options().some((o) => o.value === props.value) ? textOf(props.value) : s().default;
          return (
            <Show
              when={options().length > 5}
              fallback={
                <Choice
                  legend={label()}
                  field={props.place}
                  value={chosen()}
                  options={options()}
                  onChange={props.onValue}
                />
              }
            >
              <div data-field={props.place}>
                <SelectField
                  label={label()}
                  value={chosen()}
                  options={options()}
                  onChange={props.onValue}
                />
              </div>
            </Show>
          );
        }}
      </Match>
      <Match when={is("toggle")}>
        {(s) => (
          <div data-field={props.place}>
            <Checkbox
              label={label()}
              checked={typeof props.value === "boolean" ? props.value : s().default}
              onChange={props.onValue}
            />
          </div>
        )}
      </Match>
      <Match when={is("number")}>
        {(s) => <NumberField {...props} label={label()} setting={s()} error={error()} />}
      </Match>
      <Match when={is("products")}>
        {(s) => (
          <Group
            legend={label()}
            field={props.place}
            hint={[
              needed(),
              t("homePage.productsHint", { max: s().max, used: idsOf(props.value).length }),
            ]
              .filter(Boolean)
              .join(" ")}
            error={error()}
          >
            <ProductPicker
              value={idsOf(props.value)}
              onChange={(ids) => props.onValue(ids.slice(0, s().max))}
            />
          </Group>
        )}
      </Match>
      <Match when={is("category")}>
        <CategoryField {...props} label={label()} hint={needed()} error={error()} />
      </Match>
      <Match when={is("list")}>
        {(s) => <ListField {...props} label={label()} hint={needed()} setting={s()} />}
      </Match>
    </Switch>
  );
}

function TextIn(props: {
  place: string;
  label: string;
  texts: Texts;
  max: number;
  multiline?: boolean;
  hint?: (string | false | undefined)[];
  language: string;
  problem: ComponentFormProps["problem"];
  onTexts: (texts: Texts) => void;
}) {
  const text = () => props.texts[props.language] ?? "";
  return (
    <div data-field={props.place}>
      <TextField
        label={props.label}
        description={[
          ...(props.hint ?? []),
          emptyShows(props.texts, props.language) === "other" && t("homePage.otherLanguage"),
          t("homePage.count", { used: textLength(text()), max: props.max }),
        ]
          .filter(Boolean)
          .join(" ")}
        error={props.problem(props.place, props.language)}
        value={text()}
        onChange={(v) => props.onTexts({ ...props.texts, [props.language]: v })}
        multiline={props.multiline}
        rows={5}
        inputClass={props.multiline ? "h-auto!" : undefined}
      />
    </div>
  );
}

function PictureField(props: FieldProps & { label: string; hint?: string; error?: string }) {
  const picture = () => pictureOf(props.value);
  return (
    <div data-field={props.place} class="flex min-w-0 flex-col gap-3">
      <ContentAsset
        label={props.label}
        value={picture()?.asset_id ?? ""}
        onChange={(id) => props.onValue(id ? { ...picture(), asset_id: id } : undefined)}
      />
      <Show when={props.hint}>{(text) => <p class={hintClass}>{text()}</p>}</Show>
      <Show when={props.error}>{(text) => <p class={errorClass}>{text()}</p>}</Show>
      <Show when={picture()}>
        {(shown) => (
          <>
            <Checkbox
              label={t("homePage.decorative")}
              description={t("homePage.decorativeHint")}
              checked={shown().decorative === true}
              onChange={(decorative) =>
                props.onValue({
                  asset_id: shown().asset_id,
                  ...(decorative ? { decorative } : { alt: {} }),
                })
              }
            />
            <Show when={!shown().decorative}>
              <TextIn
                {...props}
                place={`${props.place}.alt`}
                label={t("homePage.alt")}
                texts={textsOf(shown().alt)}
                max={LIMITS.alt}
                hint={[t("homePage.altHint")]}
                onTexts={(alt) => props.onValue({ asset_id: shown().asset_id, alt })}
              />
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}

function ButtonField(props: FieldProps & { label: string; hint?: string }) {
  const button = () => buttonOf(props.value);
  return (
    <Group legend={props.label} field={props.place} hint={props.hint}>
      <div class="flex flex-col gap-4 border-l-2 border-border pl-4">
        <TextIn
          {...props}
          place={`${props.place}.label`}
          label={t("homePage.cta")}
          texts={button().label}
          max={LIMITS.label}
          hint={[]}
          onTexts={(label) => props.onValue({ ...button(), label })}
        />
        <div data-field={`${props.place}.href`}>
          <TextField
            label={t("homePage.href")}
            description={t("homePage.hrefHint")}
            error={props.problem(`${props.place}.href`)}
            value={button().href}
            onChange={(href) => props.onValue({ ...button(), href })}
          />
        </div>
      </div>
    </Group>
  );
}

function NumberField(props: {
  place: string;
  label: string;
  setting: Of<"number">;
  value: unknown;
  error?: string;
  onValue: (value: number) => void;
}) {
  const stored = () => (typeof props.value === "number" ? props.value : props.setting.default);
  const [typed, setTyped] = createSignal<string>();
  const fits = (text: string) => {
    const n = Number(text);
    return text.trim() && Number.isInteger(n) && n >= props.setting.min && n <= props.setting.max;
  };
  const wrong = () => {
    const text = typed();
    return text !== undefined && !fits(text);
  };
  const range = () =>
    t("components.numberRange", { min: props.setting.min, max: props.setting.max });
  return (
    <div data-field={props.place} class="max-w-48">
      <TextField
        type="number"
        label={props.label}
        description={wrong() || props.error ? undefined : range()}
        error={wrong() ? range() : props.error}
        value={typed() ?? String(stored())}
        onChange={(text) => {
          setTyped(text);
          if (fits(text)) props.onValue(Number(text));
        }}
      />
    </div>
  );
}

function CategoryField(props: FieldProps & { label: string; hint?: string; error?: string }) {
  const tree = useCategoryTree();
  const options = createMemo(() => {
    const known = categoryOptions(tree.data?.items ?? [], contentLocales());
    const chosen = textOf(props.value);
    const gone = chosen && tree.isSuccess && !known.some((o) => o.value === chosen);
    return [
      { value: "", label: t("common.none") },
      ...(gone ? [{ value: chosen, label: t("homePage.gone") }] : []),
      ...known,
    ];
  });
  return (
    <div data-field={props.place}>
      <SelectField
        label={props.label}
        description={props.hint}
        error={props.error}
        value={textOf(props.value)}
        options={options()}
        onChange={(id) => props.onValue(id || undefined)}
      />
    </div>
  );
}

function ListField(props: FieldProps & { label: string; hint?: string; setting: Of<"list"> }) {
  const items = () => itemsOf(props.value);
  const [opened, setOpened] = createSignal<number>();
  const [said, setSaid] = createSignal("");
  let root!: HTMLDivElement;
  createEffect(
    on(
      () => props.reveal,
      (place) => {
        const at = place?.startsWith(`${props.place}.`) && place.slice(props.place.length + 1);
        if (at) setOpened(Number.parseInt(at, 10));
      },
    ),
  );
  const nameOf = (item: Values | undefined, i: number) => {
    const languages = [props.language, ...props.locales];
    const title = item && titleOf(props.setting.item, item, languages);
    return `${i + 1}. ${title || t("components.emptyItem")}`;
  };
  const focus = (selector: string) => root.querySelector<HTMLElement>(selector)?.focus();
  const row = (i: number) => `[data-item="${i}"]`;
  const move = (i: number, by: -1 | 1) => {
    const to = i + by;
    props.onValue(moveItem(items(), i, by));
    if (opened() === i) setOpened(to);
    else if (opened() === to) setOpened(i);
    setSaid(t("components.moved", { name: nameOf(items()[to], to), count: items().length }));
    const stuck = by < 0 ? to === 0 : to === items().length - 1;
    focus(`${row(to)} [data-move="${stuck ? -by : by}"]`);
  };
  const add = () => {
    props.onValue([...items(), {}]);
    setOpened(items().length - 1);
    focus(`${row(items().length - 1)} button[aria-expanded]`);
  };
  const remove = (i: number) => {
    setSaid(t("components.removed", { name: nameOf(items()[i], i) }));
    props.onValue(removeItem(items(), i));
    setOpened(undefined);
    focus("[data-add]");
  };
  return (
    <div ref={root}>
      <Group
        legend={props.label}
        field={props.place}
        hint={[
          props.hint,
          t("components.listHint", { used: items().length, max: props.setting.max }),
        ]
          .filter(Boolean)
          .join(" ")}
        error={props.problem(props.place)}
      >
        <p role="status" class="sr-only">
          {said()}
        </p>
        <ol class="divide-y divide-border rounded-md border border-border empty:hidden">
          <Index each={items()}>
            {(item, i) => (
              <li data-item={i} class="min-w-0">
                <div class="flex items-center gap-1 px-1 py-1">
                  <button
                    type="button"
                    aria-expanded={opened() === i}
                    class="flex min-h-control min-w-0 flex-1 items-center gap-2 rounded-md px-2 text-left text-sm hover:bg-muted"
                    onClick={() => setOpened(opened() === i ? undefined : i)}
                  >
                    <Icon name={opened() === i ? "chevron-down" : "chevron-right"} />
                    <span class="min-w-0 truncate font-semibold text-heading">
                      {nameOf(item(), i)}
                    </span>
                  </button>
                  <Button
                    category="tertiary"
                    iconOnly
                    icon="chevron-up"
                    data-move="-1"
                    disabled={i === 0}
                    aria-label={`${t("common.moveUp")}: ${nameOf(item(), i)}`}
                    onClick={() => move(i, -1)}
                  />
                  <Button
                    category="tertiary"
                    iconOnly
                    icon="chevron-down"
                    data-move="1"
                    disabled={i === items().length - 1}
                    aria-label={`${t("common.moveDown")}: ${nameOf(item(), i)}`}
                    onClick={() => move(i, 1)}
                  />
                  <Button
                    category="tertiary"
                    iconOnly
                    icon="remove"
                    aria-label={`${t("common.remove")}: ${nameOf(item(), i)}`}
                    onClick={() => remove(i)}
                  />
                </div>
                <Show when={opened() === i}>
                  <div class="border-t border-border px-3 py-4">
                    <Fields
                      locales={props.locales}
                      language={props.language}
                      onLanguage={props.onLanguage}
                      problem={props.problem}
                      reveal={props.reveal}
                      at={`${props.place}.${i}.`}
                      settings={props.setting.item}
                      values={item()}
                      onChange={(values) =>
                        props.onValue(items().map((old, j) => (j === i ? values : old)))
                      }
                    />
                  </div>
                </Show>
              </li>
            )}
          </Index>
        </ol>
        <Button
          class="self-start"
          icon="plus"
          data-add
          disabled={items().length >= props.setting.max}
          aria-label={t("components.addTo", { name: props.label })}
          onClick={add}
        >
          {t("components.add")}
        </Button>
      </Group>
    </div>
  );
}
