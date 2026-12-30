import { Alert, Button, Card, Collapse, showToast, Tabs, TextField } from "@platform/ui";
import { createMutation } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, on, Show } from "solid-js";
import { languageInText, languageName, t } from "../../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import { firstContent, refusal } from "../../lib/content-api.ts";
import { pageInput, slugify } from "../../lib/content-form.ts";
import { CONTENT_LOCALES } from "../../lib/product-form.ts";
import { AiMarks } from "../AiMarks.tsx";
import { AssistantLink } from "../AssistantLink.tsx";
import { SearchFields } from "../SearchFields.tsx";

type Translation = Schemas["PageTranslation"];
const FOLDED_ERRORS = ["invalid_slug", "slug_taken", "invalid_seo"];

const FIELDS = ["title", "slug", "excerpt", "seo_title", "seo_description"] as const;
const same = (a: Translation | undefined, b: Translation | undefined) =>
  FIELDS.every((field) => (a?.[field] ?? "") === (b?.[field] ?? ""));

const allLanguages = (page: Schemas["Page"]): Translation[] => [
  ...page.translations,
  ...CONTENT_LOCALES.filter((l) => !page.translations.some((tr) => tr.locale === l)).map(
    (locale) => ({ locale, title: "", slug: "", blocks: [] }),
  ),
];

export function PageSettings(props: {
  page: Schemas["Page"];
  open: { locale?: string } | undefined;
  onOpen: (open: { locale?: string } | undefined) => void;
  onSaved: () => Promise<void>;
  onUnsaved: (save: (() => Promise<void>) | undefined) => void;
}) {
  const [stored, setStored] = createSignal(allLanguages(props.page));
  const [texts, setTexts] = createSignal(stored());
  const inLanguage = (all: Translation[], l: string) => all.find((tr) => tr.locale === l);
  const touched = createMemo(() =>
    texts().some((typed) => !same(typed, inLanguage(stored(), typed.locale))),
  );
  const [locale, setLocale] = createSignal(props.page.translations[0]?.locale ?? "cs");
  const [error, setError] = createSignal<string>();
  const [searchOpen, setSearchOpen] = createSignal(false);
  createEffect(
    on(
      () => props.page,
      (page) => {
        const answer = allLanguages(page);
        const [typed, before] = [texts(), stored()];
        setStored(answer);
        setTexts(
          answer.map((tr) => {
            const [mine, was] = [inLanguage(typed, tr.locale), inLanguage(before, tr.locale)];
            const kept = FIELDS.filter((field) => (mine?.[field] ?? "") !== (was?.[field] ?? ""));
            return { ...tr, ...Object.fromEntries(kept.map((field) => [field, mine?.[field]])) };
          }),
        );
      },
      { defer: true },
    ),
  );
  createEffect(() => {
    const wanted = props.open?.locale;
    if (wanted && texts().some((tr) => tr.locale === wanted)) setLocale(wanted);
  });
  const locales = createMemo(() => texts().map((tr) => tr.locale), [], {
    equals: (a, b) => a.join() === b.join(),
  });
  const text = (l: string) => inLanguage(texts(), l) as Translation;
  const update = (l: string, patch: Partial<Translation>) =>
    setTexts(texts().map((tr) => (tr.locale === l ? { ...tr, ...patch } : tr)));
  const rename = (l: string, title: string) => {
    const { slug, title: before } = text(l);
    const follows = !slug || (!props.page.published_at && slug === slugify(before));
    update(l, { title, ...(follows && { slug: slugify(title) }) });
  };
  const header = tenantHeader();
  const store = async () => {
    try {
      const sent = texts();
      const params = { header, path: { id: props.page.id } };
      const now = await unwrap(api.GET("/admin/v1/pages/{id}", { params }));
      const translations = sent.map((tr) => ({
        ...tr,
        blocks: now.translations.find(({ locale: l }) => l === tr.locale)?.blocks ?? [],
      }));
      const body = pageInput({ ...now, translations });
      const written = body.translations.length ? body.translations : [text(locale())];
      const untitled = written.find((tr) => !tr.title.trim());
      if (untitled) {
        setLocale(untitled.locale);
        throw new ApiError(422, "untitled", languageInText(untitled.locale));
      }
      setError(undefined);
      await unwrap(api.PUT("/admin/v1/pages/{id}", { params, body }));
      setStored(sent);
      await props.onSaved();
    } catch (e) {
      const untitled = e instanceof ApiError && e.code === "untitled" && e.detail;
      setError(untitled ? t("content.titleMissing", { language: untitled }) : refusal(e));
      if (e instanceof ApiError && FOLDED_ERRORS.includes(e.code)) setSearchOpen(true);
      props.onOpen(props.open ?? {});
      throw e;
    }
  };
  createEffect(() => props.onUnsaved(touched() ? store : undefined));
  const save = createMutation(() => ({
    mutationFn: store,
    onSuccess: () => showToast({ title: t("common.saved"), closeLabel: t("common.close") }),
  }));
  const titles = () => Object.fromEntries(texts().map((tr) => [tr.locale, tr.title]));
  return (
    <Card labelledBy="page-settings" padding="none">
      <form
        class="px-4 py-2"
        onSubmit={(e) => {
          e.preventDefault();
          save.mutate();
        }}
      >
        <Collapse
          open={props.open !== undefined}
          onToggle={(open) => props.onOpen(open ? (props.open ?? {}) : undefined)}
          summary={
            <span class="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2">
              <span id="page-settings" class="font-semibold text-heading">
                {t("pageEditor.settings")}
              </span>
              <span class="min-w-0 truncate font-normal text-muted-foreground">
                {firstContent(titles())}
              </span>
            </span>
          }
        >
          <div class="-ml-5 flex flex-col gap-4 py-3">
            <Show when={error()}>
              <Alert tone="error">{error()}</Alert>
            </Show>
            <Tabs
              label={t("content.translations")}
              value={locale()}
              onChange={setLocale}
              items={locales().map((l) => ({
                value: l,
                label: languageName(l),
                content: () => (
                  <div class="flex flex-col gap-5 pt-4">
                    <Show when={texts().some((tr) => tr.locale !== l && tr.title.trim())}>
                      <AssistantLink
                        class="-my-3 self-end"
                        verb="translate"
                        name={languageName(l)}
                        request={t("assistant.ask.pageTranslate", {
                          language: t(`assistant.into_${l as "cs" | "sk" | "en"}`),
                        })}
                      />
                    </Show>
                    <div data-part="title">
                      <TextField
                        label={t("content.title")}
                        maxLength={200}
                        value={text(l).title}
                        onChange={(title) => rename(l, title)}
                      />
                    </div>
                    <SearchFields
                      id={props.page.id}
                      blog={false}
                      translation={text(l)}
                      open={searchOpen()}
                      onOpen={setSearchOpen}
                      onChange={(patch) => update(l, patch)}
                    />
                  </div>
                ),
              }))}
            />
            <AiMarks entityType="page" entityId={props.page.id} />
            <div class="flex flex-wrap items-center gap-3">
              <Button type="submit" loading={save.isPending} disabled={!touched()}>
                {t("pageEditor.saveSettings")}
              </Button>
              <p class="min-w-0 flex-1 text-sm text-muted-foreground">
                {t(
                  props.page.status === "published"
                    ? "pageEditor.settingsLive"
                    : "pageEditor.settingsHint",
                )}
              </p>
            </div>
          </div>
        </Collapse>
      </form>
    </Card>
  );
}
