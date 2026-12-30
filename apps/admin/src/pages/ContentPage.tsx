import { Badge, Button, buttonClass, ConfirmDialog, Dialog, Icon, showToast } from "@platform/ui";
import { useParams } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, Match, Show, Switch, untrack } from "solid-js";
import { ActionButton } from "../components/ActionButton.tsx";
import { DateTimeField } from "../components/DateTimeField.tsx";
import { jumpTo } from "../components/Jumps.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { PageSettings } from "../components/sections/PageSettings.tsx";
import { SectionEditor } from "../components/sections/SectionEditor.tsx";
import { formatDateTime, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, tenantId, unwrap } from "../lib/api.ts";
import { useOpenRecord } from "../lib/assistant.ts";
import { firstContent, pageQuery, refusal } from "../lib/content-api.ts";
import { pageShopUrl, pageState } from "../lib/content-form.ts";
import { apart, type InShop, type Revision, together } from "../lib/home-page.ts";
import { tenantKey } from "../lib/me.ts";
import { fromLocalInput, toLocalInput } from "../lib/money.ts";
import { useMarkets } from "../lib/queries.ts";
import type { SectionDocument, SectionKind } from "../lib/section-document.ts";
import ContentEditor from "./ContentEditor.tsx";
import { STATE_TONE } from "./ContentPages.tsx";

type Page = Schemas["Page"];

const OFFERS: readonly SectionKind[] = [
  "page_text",
  "hero",
  "text_picture",
  "products",
  "categories",
  "blog",
  "for_you",
];

export default function ContentPage() {
  const params = useParams();
  const page = createQuery(() => pageQuery(params.id));
  const shown = () => (page.data?.id === params.id ? page.data : undefined);
  return (
    <Show when={shown()} fallback={<QueryState query={page}>{() => null}</QueryState>}>
      {(p) => (
        <Switch fallback={<ContentEditor />}>
          <Match when={p().kind === "page" && `${tenantId()}/${p().id}`} keyed>
            {(_page) => <PageOfSections start={untrack(p)} />}
          </Match>
        </Switch>
      )}
    </Show>
  );
}

function PageOfSections(props: { start: Page }) {
  const { id } = untrack(() => props.start);
  const qc = useQueryClient();
  const markets = useMarkets();
  const query = createQuery(() => pageQuery(id));
  const [drawn, setDrawn] = createSignal<InShop>();
  const page = (): Page => ({
    ...(query.data ?? props.start),
    status: drawn()?.status ?? "draft",
    published_at: drawn()?.published_at,
  });
  const listKey = tenantKey("content-pages");
  const params = { header: tenantHeader(), path: { id } };
  const changed = async () => {
    await query.refetch();
    void qc.invalidateQueries({ queryKey: listKey });
  };
  const [takenDown, setTakenDown] = createSignal<Revision>();
  const [accepted, setAccepted] = createSignal(0);
  const [settings, setSettings] = createSignal<{ locale?: string }>();
  let unsavedTitle: (() => Promise<void>) | undefined;
  const openTitle = (locale?: string) => {
    setSettings({ locale });
    jumpTo("page-settings");
    queueMicrotask(() => document.querySelector<HTMLElement>("[data-part=title] input")?.focus());
  };
  const by = (field: "title" | "slug") =>
    Object.fromEntries(page().translations.map((tr) => [tr.locale, tr[field]]));
  const slugIn = (locale: string) => by("slug")[locale] ?? page().translations[0]?.slug ?? "";
  const state = () => pageState(page());
  const date = () => {
    const at = page().published_at;
    return at ? formatDateTime(at) : "";
  };

  useOpenRecord(() => ({
    page: "content_pages",
    id,
    label: firstContent(by("title")),
    onSaved: () => void changed().then(() => setAccepted(accepted() + 1)),
  }));

  const doc: SectionDocument = {
    name: `page-${id}`,
    offers: OFFERS,
    onlyShows: ({ supported_sections: shown }) =>
      shown.includes("page_text") ? undefined : "page_text",
    read: async () => {
      const read = await unwrap(api.GET("/admin/v1/pages/{id}/sections", { params }));
      const { draft, sections, ...rest } = read;
      return {
        ...rest,
        ...apart(sections),
        draft: draft && { ...draft, ...apart(draft.sections) },
      };
    },
    save: async ({ hero, sections, revision }) => {
      const body = { sections: together({ hero, sections: sections ?? [] }), revision };
      const url = "/admin/v1/pages/{id}/sections/draft";
      return (await unwrap(api.PUT(url, { params, body }))).id;
    },
    discard: (draft) => {
      const url = "/admin/v1/pages/{id}/sections/draft";
      return unwrap(api.DELETE(url, { params: { ...params, query: { draft } } }));
    },
    publish: async (revision, when) => {
      await unsavedTitle?.();
      const url = "/admin/v1/pages/{id}/sections/publish";
      const now = await unwrap(api.POST(url, { params, body: { revision, when } }));
      const said =
        when && when !== "now"
          ? t("pageEditor.publishedLater", { date: formatDateTime(when.from) })
          : t("pageEditor.published");
      return { said, now };
    },
    versions: async () => {
      const url = "/admin/v1/pages/{id}/sections/versions";
      const { items } = await unwrap(api.GET(url, { params }));
      return items.map((v) => ({ ...v, ...apart(v.sections) }));
    },
    restore: (version) =>
      unwrap(
        api.POST("/admin/v1/pages/{id}/sections/versions/{version}/restore", {
          params: { ...params, path: { id, version } },
        }),
      ),
    preview: async (body) =>
      (await unwrap(api.POST("/admin/v1/pages/{id}/sections/preview", { params, body }))).url,
    changedAt: () => page().updated_at,
    accepted,
    draws: setDrawn,
    takenDown,
    path: (locale) => `/pages/${slugIn(locale)}`,
    placeHere: (place, locale) => {
      if (place.kind === "section") return { kind: "home" };
      if (place.kind !== "page" || !Object.values(by("slug")).includes(place.slug ?? ""))
        return place;
      if (!place.section && place.part === "title") {
        openTitle(locale);
        return undefined;
      }
      const { section: id = "page-text", at: part, block } = place;
      return { kind: "section", id, part, block };
    },
    notInShop: () => page().status !== "published",
    askForTitle: (locale) => (by("title")[locale] ? undefined : () => openTitle(locale)),
    liveChanged: () => void changed(),
    texts: () => ({
      publish: t(state() === "draft" ? "pageEditor.publish" : "pageEditor.publishChanges"),
      seen: {
        draft: t("pageEditor.previewHidden"),
        scheduled: t("pageEditor.previewWaits", { date: date() }),
        published: t("homePage.previewLive"),
      }[state()],
      nothingToPublish: {
        draft: t("pageEditor.onlyYou"),
        scheduled: t("pageEditor.waits", { date: date() }),
        published: t("homePage.allLive"),
      }[state()],
      lost: t("pageEditor.lost"),
      theirsTitle: t("pageEditor.theirsTitle"),
    }),
  };

  const shopUrl = () => pageShopUrl({ ...page(), slug: by("slug") }, markets.data);
  return (
    <>
      <PageHeader
        title={firstContent(by("title"))}
        back={{ href: "/content/pages", label: t("content.pages") }}
        description={
          <span class="flex flex-wrap items-center gap-x-3 gap-y-1">
            <Show when={drawn()}>
              <Badge tone={STATE_TONE[state()]}>{t(`content.${state()}`)}</Badge>
            </Show>
            <span>
              {state() === "scheduled"
                ? t("content.scheduledFor", { date: date() })
                : t("pageEditor.intro")}
            </span>
          </span>
        }
        actions={
          <>
            <Show when={page().status === "published"}>
              <TakeDown
                id={id}
                onDone={async (now) => {
                  setTakenDown(now);
                  await changed();
                }}
              />
            </Show>
            <Show when={shopUrl()}>
              {(href) => (
                <a href={href()} target="_blank" rel="noreferrer" class={buttonClass()}>
                  <Icon name="external-link" />
                  {t("content.viewPublishedPage")}
                </a>
              )}
            </Show>
          </>
        }
      />
      <SectionEditor
        doc={doc}
        above={
          <PageSettings
            page={page()}
            open={settings()}
            onOpen={setSettings}
            onSaved={changed}
            onUnsaved={(save) => {
              unsavedTitle = save;
            }}
          />
        }
        actions={(editor) => (
          <>
            <Show when={state() === "scheduled"}>
              <ActionButton
                pending={editor.publishing() === "now"}
                off={editor.off()}
                onClick={() => editor.publish("now")}
              >
                {t("pageEditor.publishNow")}
              </ActionButton>
            </Show>
            <Show when={state() !== "published"}>
              <PublishLater
                page={page()}
                pending={typeof editor.publishing() === "object"}
                off={editor.off()}
                onPublish={(from) => editor.publish({ from })}
              />
            </Show>
          </>
        )}
      />
    </>
  );
}

function PublishLater(props: {
  page: Page;
  pending: boolean;
  off: boolean;
  onPublish: (from: string) => void;
}) {
  const [open, setOpen] = createSignal(false);
  const [at, setAt] = createSignal("");
  const show = () => {
    const tomorrow = new Date();
    tomorrow.setDate(tomorrow.getDate() + 1);
    tomorrow.setHours(9, 0, 0, 0);
    const known = pageState(props.page) === "scheduled" && props.page.published_at;
    setAt(toLocalInput(known || tomorrow.toISOString()));
    setOpen(true);
  };
  return (
    <>
      <ActionButton pending={props.pending} off={props.off} onClick={show}>
        {t(pageState(props.page) === "scheduled" ? "pageEditor.moveDate" : "pageEditor.later")}
      </ActionButton>
      <Dialog
        open={open()}
        onOpenChange={setOpen}
        size="sm"
        title={t("pageEditor.laterTitle")}
        footer={
          <>
            <Button onClick={() => setOpen(false)}>{t("common.cancel")}</Button>
            <Button
              variant="confirm"
              disabled={!at()}
              onClick={() => {
                const from = fromLocalInput(at());
                if (!from) return;
                setOpen(false);
                props.onPublish(from);
              }}
            >
              {t("pageEditor.laterConfirm")}
            </Button>
          </>
        }
      >
        <DateTimeField
          label={t("content.publishOn")}
          hint={t("pageEditor.laterHint")}
          value={at()}
          onChange={setAt}
        />
      </Dialog>
    </>
  );
}

function TakeDown(props: { id: string; onDone: (now: Revision) => Promise<void> }) {
  const [asking, setAsking] = createSignal(false);
  const params = { header: tenantHeader(), path: { id: untrack(() => props.id) } };
  const down = createMutation(() => ({
    mutationFn: async () => {
      const url = "/admin/v1/pages/{id}/sections/take-down";
      await props.onDone(await unwrap(api.POST(url, { params })));
    },
    onSuccess: () => {
      setAsking(false);
      showToast({ title: t("pageEditor.takenDown"), closeLabel: t("common.close") });
    },
    onError: (e: unknown) => {
      setAsking(false);
      const title = e instanceof ApiError ? refusal(e) : t("errors.network");
      showToast({ tone: "error", title, closeLabel: t("common.close") });
    },
  }));
  return (
    <>
      <Button onClick={() => setAsking(true)}>{t("pageEditor.takeDown")}</Button>
      <ConfirmDialog
        open={asking()}
        onOpenChange={setAsking}
        title={t("pageEditor.takeDownTitle")}
        description={t("pageEditor.takeDownText")}
        confirmLabel={t("pageEditor.takeDown")}
        cancelLabel={t("common.cancel")}
        danger
        pending={down.isPending}
        onConfirm={() => down.mutate()}
      />
    </>
  );
}
