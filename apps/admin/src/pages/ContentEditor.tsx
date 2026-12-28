import {
  Alert,
  Badge,
  Button,
  buttonClass,
  Card,
  Checkbox,
  Collapse,
  Icon,
  SelectField,
  showToast,
  Tabs,
  TextField,
} from "@platform/ui";
import { useLocation, useNavigate, useParams } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, onCleanup, Show } from "solid-js";
import { AiMarks } from "../components/AiMarks.tsx";
import { AssistantLink } from "../components/AssistantLink.tsx";
import { BlockEditor } from "../components/BlockEditor.tsx";
import { ContentAsset } from "../components/ContentAsset.tsx";
import { DateTimeField } from "../components/DateTimeField.tsx";
import { Jumps } from "../components/Jumps.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { PhoneView } from "../components/PhoneView.tsx";
import { contentLocales, formatDateTime, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, submission, tenantHeader, unwrap } from "../lib/api.ts";
import { useOpenRecord } from "../lib/assistant.ts";
import { type Beside, useBeside } from "../lib/beside.ts";
import { firstContent, refusal } from "../lib/content-api.ts";
import {
  inState,
  type PageState,
  pageInput,
  pageShopUrl,
  pageState,
  publishable,
  saveEffect,
  slugify,
} from "../lib/content-form.ts";
import { tenantKey } from "../lib/me.ts";
import { fromLocalInput, toLocalInput } from "../lib/money.ts";
import type { PagePlace, PageTitle } from "../lib/preview-place.ts";
import { CONTENT_LOCALES } from "../lib/product-form.ts";
import { useMarkets } from "../lib/queries.ts";
import { STATE_TONE } from "./ContentPages.tsx";

type Translation = Schemas["PageTranslation"];

const STATES: readonly PageState[] = ["draft", "published", "scheduled"];
const FOLDED_ERRORS = ["invalid_slug", "slug_taken", "invalid_seo"];

const pageQuery = (id: string | undefined) => ({
  queryKey: tenantKey("content-page", id),
  enabled: !!id,
  queryFn: () =>
    unwrap(
      api.GET("/admin/v1/pages/{id}", {
        params: { header: tenantHeader(), path: { id: id ?? "" } },
      }),
    ),
});
const listOf = (blog: boolean) => (blog ? "/content/blog" : "/content/pages");

export default function ContentEditor() {
  const params = useParams();
  const location = useLocation();
  const blog = () => location.pathname.startsWith("/content/blog");
  const markets = useMarkets();
  const page = createQuery(() => pageQuery(params.id));
  const [language, setLanguage] = createSignal("cs");
  const saved = () => (page.data?.id === params.id ? page.data : undefined);
  const texts = (field: "title" | "slug") =>
    Object.fromEntries((saved()?.translations ?? []).map((tr) => [tr.locale, tr[field]]));
  const shopUrl = () => {
    const p = saved();
    return p && pageShopUrl({ ...p, slug: texts("slug") }, markets.data);
  };
  const shown = () => {
    const p = saved();
    if (p?.kind !== "page" || pageState(p) !== "published") return undefined;
    return p.translations.find((tr) => tr.locale === language()) ?? p.translations[0];
  };
  return (
    <>
      <PageHeader
        title={
          saved()
            ? firstContent(texts("title"))
            : t(blog() ? "content.newPost" : params.id ? "content.page" : "content.newPage")
        }
        back={{ href: listOf(blog()), label: t(blog() ? "content.blog" : "content.pages") }}
        description={
          <Show when={saved()}>
            {(p) => (
              <span class="flex flex-wrap items-center gap-x-3 gap-y-1">
                <Badge tone={STATE_TONE[pageState(p())]}>{t(`content.${pageState(p())}`)}</Badge>
                <span>{t("content.updatedOn", { date: formatDateTime(p().updated_at) })}</span>
              </span>
            )}
          </Show>
        }
        actions={
          <>
            <Show when={shown()}>
              {(tr) => (
                <PhoneView path={`/pages/${tr().slug}`} locale={tr().locale} title={tr().title} />
              )}
            </Show>
            <Show when={shopUrl()}>
              {(href) => (
                <a href={href()} target="_blank" rel="noreferrer" class={buttonClass()}>
                  <Icon name="external-link" />
                  {t(blog() ? "content.viewPublishedPost" : "content.viewPublishedPage")}
                </a>
              )}
            </Show>
          </>
        }
      />
      <Jumps
        label={t("content.parts")}
        to={[
          {
            headingId: "visibility",
            label: t(blog() ? "content.visibilityAndCover" : "content.visibility"),
          },
        ]}
      />
      <PageEditor id={params.id} blog={blog()} onLanguage={setLanguage} />
    </>
  );
}

interface PageBeside extends Omit<Beside<PagePlace>, "onSaved"> {
  onSaved: (slug: string | undefined) => void;
  locale: string;
  address: string;
  onTitle: (title: PageTitle | undefined) => void;
}

export function PageEditor(props: {
  id: string | undefined;
  blog: boolean;
  onLanguage?: (locale: string) => void;
  beside?: PageBeside;
}) {
  const navigate = useNavigate();
  const qc = useQueryClient();
  const blog = () => props.blog;
  const blank = (): Schemas["PageInput"] => ({
    kind: blog() ? "blog_post" : "page",
    status: "draft",
    translations: CONTENT_LOCALES.map((locale) => ({ locale, title: "", slug: "", blocks: [] })),
  });
  let form: HTMLFormElement | undefined;
  const [draft, setDraft] = createSignal(blank()),
    [untouched, setUntouched] = createSignal(draft()),
    [arranged, setArranged] = createSignal(false),
    [loaded, setLoaded] = createSignal(""),
    [error, setError] = createSignal<string>(),
    [locale, setLocale] = createSignal("cs");
  createEffect(() => props.onLanguage?.(locale()));
  const [editedSlugs, setEditedSlugs] = createSignal<Set<string>>(new Set());
  const [seoOpen, setSeoOpen] = createSignal(false);
  const page = createQuery(() => pageQuery(props.id));
  const load = (p: Schemas["Page"]) => {
    setDraft({
      ...p,
      translations: [
        ...p.translations,
        ...CONTENT_LOCALES.filter((l) => !p.translations.some((tr) => tr.locale === l)).map(
          (locale) => ({ locale, title: "", slug: "", blocks: [] }),
        ),
      ],
    });
    setUntouched(draft());
    setArranged(false);
    setEditedSlugs(new Set(p.translations.map((tr) => tr.locale)));
  };
  createEffect(() => {
    const key = JSON.stringify(tenantKey("edit", props.id ?? listOf(blog())));
    if (loaded() === key) return;
    if (!props.id) {
      setDraft(blank());
      setEditedSlugs(new Set<string>());
      setLoaded(key);
    } else if (page.data) {
      load(page.data);
      setLoaded(key);
    }
    setError(undefined);
  });
  const reload = async () => {
    await page.refetch();
    setLoaded("");
  };
  useOpenRecord(() => {
    const p = page.data;
    if (!p || p.id !== props.id) return undefined;
    const titles = contentLocales().map((l) => p.translations.find((tr) => tr.locale === l)?.title);
    return {
      page: blog() ? "blog" : "content_pages",
      id: p.id,
      label: titles.find(Boolean) ?? t("content.title"),
      onSaved: () => void reload(),
    };
  });
  const translatable = (l: string) =>
    !!props.id && draft().translations.some((tr) => tr.locale !== l && tr.title.trim());
  const translation = (l: string): Translation =>
    draft().translations.find((tr) => tr.locale === l) ?? {
      locale: l,
      title: "",
      slug: "",
      blocks: [],
    };
  const update = (l: string, patch: Partial<Translation>) =>
    setDraft((d) => ({
      ...d,
      translations: d.translations.map((tr) => (tr.locale === l ? { ...tr, ...patch } : tr)),
    }));
  let alive = true;
  onCleanup(() => {
    alive = false;
  });
  const creation = submission();
  const save = createMutation(() => ({
    mutationFn: async (sent: Schemas["PageInput"]) => {
      setError(undefined);
      const body = pageInput(publishable(sent, savedState()));
      const header = props.id ? tenantHeader() : creation.header(body);
      const key = tenantKey("content-pages");
      const detailKey = tenantKey("content-page");
      const destination = props.id ? undefined : listOf(blog());
      const result = await (props.id
        ? unwrap(
            api.PUT("/admin/v1/pages/{id}", { params: { header, path: { id: props.id } }, body }),
          )
        : unwrap(api.POST("/admin/v1/pages", { params: { header: creation.header(body) }, body })));
      return { result, key, detailKey, destination };
    },
    onSuccess: async ({ result, key, detailKey, destination }, sent) => {
      qc.setQueryData([...detailKey, result.id], result);
      props.beside?.onSaved(
        result.translations.find((tr) => tr.locale === props.beside?.locale)?.slug,
      );
      creation.done();
      if (alive && !destination && draft() === sent) load(result);
      await qc.invalidateQueries({ queryKey: key });
      if (!alive) return;
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
      if (destination) navigate(`${destination}/${result.id}`, { replace: true });
    },
    onError: (e: unknown) => {
      setError(refusal(e));
      if (e instanceof ApiError && FOLDED_ERRORS.includes(e.code)) setSeoOpen(true);
    },
  }));
  const savedState = () => {
    const now = saved();
    return now && pageState(now);
  };
  const submit = () => {
    const written = pageInput(draft()).translations;
    const untitled = written.length ? written.find((tr) => !tr.title.trim()) : { locale: "cs" };
    if (!untitled) return save.mutate(draft());
    setLocale(untitled.locale);
    setError(
      t("content.titleMissing", {
        language: t(`common.locale_${untitled.locale as "cs" | "sk" | "en"}`),
      }),
    );
  };
  const scheduled = () => pageState(draft()) === "scheduled";
  const saved = () => (page.data?.id === props.id ? page.data : undefined);
  useBeside(() => props.beside, {
    ready: () => Boolean(props.id && loaded().includes(props.id)),
    unsaved: () => draft() !== untouched(),
    goTo: ({ part, block, of }) => {
      const shown = CONTENT_LOCALES.find((l) => l === props.beside?.locale);
      if (shown) setLocale(shown);
      const known =
        !arranged() &&
        saved()?.translations.find((tr) => tr.locale === shown)?.blocks?.length === of;
      const at = part ? `[data-part="${part}"]` : known && `[data-block="${block}"]`;
      if (at)
        form
          ?.querySelector<HTMLElement>(`${at} :is(input, textarea, select, [contenteditable])`)
          ?.focus();
    },
  });
  createEffect(() => {
    if (!props.beside) return;
    const { locale: shown, address, onTitle } = props.beside;
    const text = translation(shown).title.trim();
    const before = saved()?.translations.find((tr) => tr.locale === shown)?.title;
    onTitle(text ? { id: address, part: "heading", text, changed: text !== before } : undefined);
  });
  const saveLabel = () => {
    const effect = saveEffect(savedState(), pageState(draft()));
    if (effect === "updateLive" && blog()) return t("content.save.updateLiveArticle");
    const at = draft().published_at;
    return t(`content.save.${effect}`, { date: at ? formatDateTime(at) : "" });
  };
  const seoSummary = (tr: Translation) =>
    t(tr.seo_title?.trim() || tr.seo_description?.trim() ? "content.seoOwn" : "content.seoAuto");
  const excerpt = (l: string) => (
    <TextField
      label={t("content.excerpt")}
      description={t(blog() ? "content.excerptHint" : "content.excerptPageHint")}
      multiline
      maxLength={500}
      value={translation(l).excerpt ?? ""}
      onChange={(value) => update(l, { excerpt: value })}
    />
  );
  const editor = () => (
    <form
      id="content-form"
      ref={form}
      class="grid items-start gap-4 @4xl:grid-cols-[minmax(0,1fr)_20rem]"
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
    >
      <div class="flex min-w-0 flex-col gap-4">
        <Show when={draft().kind === "legal"}>
          <Alert tone="warning">{t("content.notice")}</Alert>
        </Show>
        <Show when={draft().legal_type === "cookies" && page.data?.legal_template_version}>
          <Checkbox
            label={t("content.stillCoversExperiments")}
            checked={draft().still_covers_experiments ?? false}
            onChange={(still_covers_experiments) =>
              setDraft((d) => ({ ...d, still_covers_experiments }))
            }
          />
        </Show>
        <Show when={error()}>
          <Alert tone="error">{error()}</Alert>
        </Show>
        <Card>
          <Tabs
            label={t("content.translations")}
            value={locale()}
            onChange={setLocale}
            items={CONTENT_LOCALES.map((l) => ({
              value: l,
              label: (
                <>
                  {t(`common.locale_${l}`)}
                  <Show
                    when={translation(l).title.trim() || translation(l).blocks?.length}
                    fallback={<span class="ml-1 text-xs">{t("content.noText")}</span>}
                  >
                    <span
                      class="ml-1 text-success-700 group-data-[selected]:text-current"
                      aria-hidden="true"
                    >
                      •
                    </span>
                  </Show>
                </>
              ),
              content: () => (
                <div class="flex flex-col gap-5 pt-4">
                  <Show when={translatable(l)}>
                    <AssistantLink
                      class="-my-3 self-end"
                      verb="translate"
                      name={t(`common.locale_${l}`)}
                      request={t(
                        blog() ? "assistant.ask.articleTranslate" : "assistant.ask.pageTranslate",
                        { language: t(`assistant.into_${l}`) },
                      )}
                    />
                  </Show>
                  <div data-part="title">
                    <TextField
                      label={t("content.title")}
                      maxLength={200}
                      value={translation(l).title}
                      onChange={(title) =>
                        update(l, {
                          title,
                          ...(!editedSlugs().has(l) ? { slug: slugify(title) } : {}),
                        })
                      }
                    />
                  </div>
                  <Show when={blog()}>{excerpt(l)}</Show>
                  <BlockEditor
                    blocks={translation(l).blocks ?? []}
                    onChange={(blocks) => update(l, { blocks })}
                    onArrange={(blocks) => {
                      setArranged(true);
                      update(l, { blocks });
                    }}
                  />
                  <section
                    aria-label={t("content.seo")}
                    class="rounded-md border border-border px-3 py-1"
                  >
                    <Collapse
                      open={seoOpen()}
                      onToggle={setSeoOpen}
                      summary={
                        <span class="flex min-w-0 flex-1 flex-wrap items-baseline justify-between gap-x-4">
                          <span>{t("content.seo")}</span>
                          <span class="min-w-0 truncate font-normal text-muted-foreground">
                            {seoSummary(translation(l))}
                          </span>
                        </span>
                      }
                    >
                      <div class="-ml-5 flex flex-col gap-5 pb-3">
                        <TextField
                          label={t("content.slug")}
                          description={t("content.slugHint", {
                            path: `${blog() ? "/blog" : "/pages"}/${translation(l).slug || "…"}`,
                          })}
                          value={translation(l).slug}
                          onChange={(slug) => {
                            setEditedSlugs(new Set([...editedSlugs(), l]));
                            update(l, { slug });
                          }}
                        />
                        <div class="relative">
                          <Show when={props.id}>
                            <AssistantLink
                              class="absolute -top-1 right-0"
                              name={t("assistant.seoTexts")}
                              request={t(
                                blog() ? "assistant.ask.articleSeo" : "assistant.ask.pageSeo",
                                { language: t(`assistant.in_${l}`) },
                              )}
                            />
                          </Show>
                          <TextField
                            label={t("content.seoTitle")}
                            description={t("content.seoTitleHint")}
                            maxLength={200}
                            value={translation(l).seo_title ?? ""}
                            onChange={(seo_title) => update(l, { seo_title })}
                          />
                        </div>
                        <TextField
                          label={t("content.seoDescription")}
                          multiline
                          maxLength={500}
                          value={translation(l).seo_description ?? ""}
                          onChange={(seo_description) => update(l, { seo_description })}
                        />
                        <Show when={!blog()}>{excerpt(l)}</Show>
                      </div>
                    </Collapse>
                  </section>
                </div>
              ),
            }))}
          />
        </Card>
        <Show when={props.id}>{(id) => <AiMarks entityType="page" entityId={id()} />}</Show>
      </div>
      <aside class="flex min-w-0 flex-col gap-4">
        <Card labelledBy="visibility" title={t("content.visibility")}>
          <div class="flex flex-col gap-5">
            <SelectField
              label={t("content.status")}
              description={t(`content.stateHint.${pageState(draft())}`)}
              value={pageState(draft())}
              options={STATES.map((value) => ({ value, label: t(`content.${value}`) }))}
              onChange={(v) => {
                const state = STATES.find((x) => x === v) ?? "draft";
                setDraft((d) => ({ ...d, ...inState(d, state) }));
              }}
            />
            <Show when={scheduled() || blog()}>
              <DateTimeField
                label={t(scheduled() ? "content.publishOn" : "content.postDate")}
                hint={scheduled() ? undefined : t("content.postDateHint")}
                value={toLocalInput(draft().published_at)}
                onChange={(v) => {
                  if (scheduled() && !v) return;
                  setDraft((d) => ({ ...d, published_at: fromLocalInput(v) }));
                }}
              />
            </Show>
          </div>
        </Card>
        <Show when={blog()}>
          <div data-part="image">
            <Card>
              <ContentAsset
                label={t("content.cover")}
                value={draft().image_asset_id ?? ""}
                onChange={(image_asset_id) =>
                  setDraft((d) => ({ ...d, image_asset_id: image_asset_id || null }))
                }
              />
            </Card>
          </div>
        </Show>
      </aside>
      <div class="sticky bottom-(--bottom-bar) z-10 flex flex-wrap items-center gap-2 border-t border-border bg-ground py-3 @4xl:col-span-2">
        <Button type="submit" variant="confirm" loading={save.isPending}>
          {saveLabel()}
        </Button>
      </div>
    </form>
  );
  return (
    <Show when={props.id} fallback={editor()}>
      <QueryState query={page}>{() => editor()}</QueryState>
    </Show>
  );
}
