import {
  Alert,
  Button,
  Card,
  Checkbox,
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
import { PageHeader, QueryState } from "../components/Page.tsx";
import { contentLocales, t } from "../i18n/index.ts";
import { api, type Schemas, submission, tenantHeader, unwrap } from "../lib/api.ts";
import { useOpenRecord } from "../lib/assistant.ts";
import { contentError } from "../lib/content-api.ts";
import { pageInput, slugify } from "../lib/content-form.ts";
import { tenantKey } from "../lib/me.ts";
import { fromLocalInput, toLocalInput } from "../lib/money.ts";
import { CONTENT_LOCALES } from "../lib/product-form.ts";

type Translation = Schemas["PageTranslation"];
export default function ContentEditor() {
  const params = useParams(),
    location = useLocation(),
    navigate = useNavigate(),
    qc = useQueryClient();
  const blog = () => location.pathname.startsWith("/content/blog");
  const base = () => (blog() ? "/content/blog" : "/content/pages");
  const blank = (): Schemas["PageInput"] => ({
    kind: blog() ? "blog_post" : "page",
    status: "draft",
    translations: CONTENT_LOCALES.map((locale) => ({ locale, title: "", slug: "", blocks: [] })),
  });
  const [draft, setDraft] = createSignal(blank()),
    [loaded, setLoaded] = createSignal(""),
    [error, setError] = createSignal<string>(),
    [locale, setLocale] = createSignal("cs");
  const [editedSlugs, setEditedSlugs] = createSignal<Set<string>>(new Set());
  const page = createQuery(() => ({
    queryKey: tenantKey("content-page", params.id),
    enabled: !!params.id,
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/pages/{id}", {
          params: { header: tenantHeader(), path: { id: params.id ?? "" } },
        }),
      ),
  }));
  createEffect(() => {
    const key = JSON.stringify(tenantKey("edit", params.id ?? location.pathname));
    if (loaded() === key) return;
    if (!params.id) {
      setDraft(blank());
      setEditedSlugs(new Set<string>());
      setLoaded(key);
    } else if (page.data) {
      const p = page.data;
      setDraft({
        ...p,
        translations: [
          ...p.translations,
          ...CONTENT_LOCALES.filter((l) => !p.translations.some((tr) => tr.locale === l)).map(
            (locale) => ({ locale, title: "", slug: "", blocks: [] }),
          ),
        ],
      });
      setEditedSlugs(new Set(p.translations.map((tr) => tr.locale)));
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
    if (!p || p.id !== params.id) return undefined;
    const titles = contentLocales().map((l) => p.translations.find((tr) => tr.locale === l)?.title);
    return {
      page: blog() ? "blog" : "content_pages",
      id: p.id,
      label: titles.find(Boolean) ?? t("content.title"),
      onSaved: () => void reload(),
    };
  });
  const translatable = (l: string) =>
    !!params.id && draft().translations.some((tr) => tr.locale !== l && tr.title.trim());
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
    mutationFn: async () => {
      setError(undefined);
      const d = draft();
      const body = pageInput(d);
      const header = params.id ? tenantHeader() : creation.header(body);
      const key = tenantKey("content-pages");
      const detailKey = tenantKey("content-page");
      const destination = base();
      const result = await (params.id
        ? unwrap(
            api.PUT("/admin/v1/pages/{id}", { params: { header, path: { id: params.id } }, body }),
          )
        : unwrap(api.POST("/admin/v1/pages", { params: { header: creation.header(body) }, body })));
      return { result, key, detailKey, destination };
    },
    onSuccess: async ({ result, key, detailKey, destination }) => {
      qc.setQueryData([...detailKey, result.id], result);
      creation.done();
      await qc.invalidateQueries({ queryKey: key });
      if (!alive) return;
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
      navigate(destination);
    },
    onError: (e: unknown) => setError(contentError(e)),
  }));
  const editor = () => (
    <form
      id="content-form"
      class="grid items-start gap-4 @4xl:grid-cols-[minmax(0,1fr)_20rem]"
      onSubmit={(e) => {
        e.preventDefault();
        save.mutate();
      }}
    >
      <aside class="flex min-w-0 flex-col gap-4 @4xl:order-last">
        <Card>
          <div class="flex flex-col gap-5">
            <SelectField
              label={t("content.status")}
              value={draft().status ?? "draft"}
              options={[
                { value: "draft", label: t("content.draft") },
                { value: "published", label: t("content.published") },
              ]}
              onChange={(v) =>
                setDraft((d) => ({ ...d, status: v === "published" ? "published" : "draft" }))
              }
            />
            <DateTimeField
              label={t("content.publishDate")}
              value={toLocalInput(draft().published_at)}
              onChange={(v) => setDraft((d) => ({ ...d, published_at: fromLocalInput(v) }))}
            />
          </div>
        </Card>
        <Show when={blog()}>
          <Card>
            <ContentAsset
              label={t("content.cover")}
              value={draft().image_asset_id ?? ""}
              onChange={(image_asset_id) =>
                setDraft((d) => ({ ...d, image_asset_id: image_asset_id || null }))
              }
            />
          </Card>
        </Show>
      </aside>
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
              label: l.toUpperCase(),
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
                  <TextField
                    label={t("content.title")}
                    value={translation(l).title}
                    onChange={(title) =>
                      update(l, {
                        title,
                        ...(!editedSlugs().has(l) ? { slug: slugify(title) } : {}),
                      })
                    }
                  />
                  <TextField
                    label={t("content.slug")}
                    value={translation(l).slug}
                    onChange={(slug) => {
                      setEditedSlugs(new Set([...editedSlugs(), l]));
                      update(l, { slug });
                    }}
                  />
                  <TextField
                    label={t("content.excerpt")}
                    multiline
                    value={translation(l).excerpt ?? ""}
                    onChange={(excerpt) => update(l, { excerpt })}
                  />
                  <div class="grid gap-5 sm:grid-cols-2">
                    <div class="relative">
                      <Show when={params.id}>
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
                        value={translation(l).seo_title ?? ""}
                        onChange={(seo_title) => update(l, { seo_title })}
                      />
                    </div>
                    <TextField
                      label={t("content.seoDescription")}
                      multiline
                      value={translation(l).seo_description ?? ""}
                      onChange={(seo_description) => update(l, { seo_description })}
                    />
                  </div>
                  <BlockEditor
                    blocks={translation(l).blocks ?? []}
                    onChange={(blocks) => update(l, { blocks })}
                  />
                </div>
              ),
            }))}
          />
        </Card>
        <Show when={params.id}>{(id) => <AiMarks entityType="page" entityId={id()} />}</Show>
      </div>
    </form>
  );
  return (
    <>
      <PageHeader
        title={t(params.id ? "content.editPage" : blog() ? "content.newPost" : "content.newPage")}
        back={{ href: base(), label: t(blog() ? "content.blog" : "content.pages") }}
        actions={
          <Button type="submit" form="content-form" variant="confirm" loading={save.isPending}>
            {t("common.save")}
          </Button>
        }
      />
      <Show when={params.id} fallback={editor()}>
        <QueryState query={page}>{() => editor()}</QueryState>
      </Show>
    </>
  );
}
