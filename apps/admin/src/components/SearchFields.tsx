import { Collapse, TextField } from "@platform/ui";
import { Show } from "solid-js";
import { t } from "../i18n/index.ts";
import type { Schemas } from "../lib/api.ts";
import { AssistantLink } from "./AssistantLink.tsx";

type Translation = Schemas["PageTranslation"];

export function Excerpt(props: {
  blog: boolean;
  value: string | undefined;
  onChange: (excerpt: string) => void;
}) {
  return (
    <TextField
      label={t("content.excerpt")}
      description={t(props.blog ? "content.excerptHint" : "content.excerptPageHint")}
      multiline
      maxLength={500}
      value={props.value ?? ""}
      onChange={props.onChange}
    />
  );
}

/** The address of a page or post in one language and what search engines show of it. */
export function SearchFields(props: {
  id: string | undefined;
  blog: boolean;
  translation: Translation;
  open: boolean;
  onOpen: (open: boolean) => void;
  onChange: (patch: Partial<Translation>) => void;
}) {
  const tr = () => props.translation;
  const summary = () =>
    t(
      tr().seo_title?.trim() || tr().seo_description?.trim() ? "content.seoOwn" : "content.seoAuto",
    );
  return (
    <section aria-label={t("content.seo")} class="rounded-md border border-border px-3 py-1">
      <Collapse
        open={props.open}
        onToggle={props.onOpen}
        summary={
          <span class="flex min-w-0 flex-1 flex-wrap items-baseline justify-between gap-x-4">
            <span>{t("content.seo")}</span>
            <span class="min-w-0 truncate font-normal text-muted-foreground">{summary()}</span>
          </span>
        }
      >
        <div class="-ml-5 flex flex-col gap-5 pb-3">
          <TextField
            label={t("content.slug")}
            description={t("content.slugHint", {
              path: `${props.blog ? "/blog" : "/pages"}/${tr().slug || "…"}`,
            })}
            value={tr().slug}
            onChange={(slug) => props.onChange({ slug })}
          />
          <div class="relative">
            <Show when={props.id}>
              <AssistantLink
                class="absolute -top-1 right-0"
                name={t("assistant.seoTexts")}
                request={t(props.blog ? "assistant.ask.articleSeo" : "assistant.ask.pageSeo", {
                  language: t(`assistant.in_${tr().locale as "cs" | "sk" | "en"}`),
                })}
              />
            </Show>
            <TextField
              label={t("content.seoTitle")}
              description={t("content.seoTitleHint")}
              maxLength={200}
              value={tr().seo_title ?? ""}
              onChange={(seo_title) => props.onChange({ seo_title })}
            />
          </div>
          <TextField
            label={t("content.seoDescription")}
            multiline
            maxLength={500}
            value={tr().seo_description ?? ""}
            onChange={(seo_description) => props.onChange({ seo_description })}
          />
          <Show when={!props.blog}>
            <Excerpt
              blog={false}
              value={tr().excerpt}
              onChange={(excerpt) => props.onChange({ excerpt })}
            />
          </Show>
        </div>
      </Collapse>
    </section>
  );
}
