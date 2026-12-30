import { Alert, Button, buttonClass } from "@platform/ui";
import { A } from "@solidjs/router";
import { createMemo, createSignal, Match, Show, Switch, untrack } from "solid-js";
import { t } from "../../i18n/index.ts";
import type { Beside, Moved } from "../../lib/beside.ts";
import { useContentPages } from "../../lib/content-api.ts";
import {
  type Languages,
  type MenuPlace,
  type PageTitle,
  pageAt,
  type TextPlace,
} from "../../lib/preview-place.ts";
import { jumpTo } from "../Jumps.tsx";
import { lazyPage } from "../lazyPage.tsx";
import { QueryState } from "../Page.tsx";

const BrandEditor = lazyPage(async () => ({
  default: (await import("../../pages/Brand.tsx")).BrandEditor,
}));
const MenuEditor = lazyPage(async () => ({
  default: (await import("../../pages/ContentMenus.tsx")).MenuEditor,
}));
const PageEditor = lazyPage(async () => ({
  default: (await import("../../pages/ContentEditor.tsx")).PageEditor,
}));

export type BesidePlace = { kind: "logo" } | (MenuPlace & Languages) | TextPlace;

const isText = (place: BesidePlace): place is TextPlace =>
  place.kind === "page" || place.kind === "post";
const textKey = ({ slug, locale, marketLocale }: TextPlace) => `${marketLocale}/${locale}/${slug}`;

export const sameEditor = (a: BesidePlace, b: BesidePlace) =>
  a.kind === b.kind && (!isText(a) || !isText(b) || textKey(a) === textKey(b));

const TITLES = {
  logo: "brand.title",
  menu: "content.menus",
  page: "content.page",
  post: "content.blog",
} as const;

export function EditorBeside(props: {
  place: BesidePlace;
  onUnsaved: (unsaved: boolean) => void;
  onSaved: (moved?: Moved) => void;
  onTitle: (title: PageTitle | undefined) => void;
  onBack: () => void;
}) {
  const beside = <P extends BesidePlace>(place: P): Beside<P> => ({
    place,
    onUnsaved: props.onUnsaved,
    onSaved: props.onSaved,
  });
  const at = <K extends BesidePlace["kind"]>(...kinds: K[]) =>
    kinds.some((kind) => kind === props.place.kind)
      ? (props.place as Extract<BesidePlace, { kind: K }>)
      : undefined;
  return (
    <section
      id="home-beside"
      aria-labelledby="home-beside-title"
      class="@container flex min-w-0 flex-col gap-4"
    >
      <div class="flex flex-wrap gap-2">
        <Button size="small" icon="chevron-left" onClick={() => props.onBack()}>
          {t("homePage.backToSections")}
        </Button>
        <Button size="small" class="@4xl:hidden" onClick={() => jumpTo("home-preview")}>
          {t("homePage.backToPreview")}
        </Button>
      </div>
      <div>
        <h2 id="home-beside-title" tabIndex={-1} class="text-base font-semibold text-heading">
          {t(TITLES[props.place.kind])}
        </h2>
        <p class="text-sm text-muted-foreground">{t("homePage.besideLive")}</p>
      </div>
      <Switch>
        <Match when={at("logo")}>{(place) => <BrandEditor beside={beside(place())} />}</Match>
        <Match when={at("menu")}>{(place) => <MenuEditor beside={beside(place())} />}</Match>
        <Match when={at("page", "post")}>
          {(place) => (
            <Show when={textKey(place())} keyed>
              {(_text) => <PageBeside beside={beside(place())} onTitle={props.onTitle} />}
            </Show>
          )}
        </Match>
      </Switch>
    </section>
  );
}

function PageBeside(props: {
  beside: Beside<TextPlace>;
  onTitle: (title: PageTitle | undefined) => void;
}) {
  const pages = useContentPages();
  const place = () => props.beside.place;
  const found = createMemo<ReturnType<typeof pageAt>>(
    (opened) => opened ?? pageAt(pages.data?.items ?? [], place()),
  );
  const blog = () => place().kind === "post";
  const [slug, setSlug] = createSignal(untrack(place).slug);
  const address = () => `${blog() ? "/blog" : "/pages"}/${slug()}`;
  return (
    <Show when={pages.data} fallback={<QueryState query={pages}>{() => null}</QueryState>}>
      <Show
        when={found()}
        fallback={
          <Alert
            tone="info"
            actions={
              <A
                href={blog() ? "/content/blog" : "/content/pages"}
                class={buttonClass({ size: "small" })}
              >
                {t(`homePage.pointedOpen.${blog() ? "post" : "page"}`)}
              </A>
            }
          >
            {t(`homePage.pointed.${blog() ? "post" : "page"}`)}
          </Alert>
        }
      >
        {(page) => (
          <Show
            when={page().kind !== "page"}
            fallback={
              <Alert
                tone="info"
                title={page().title}
                actions={
                  <A
                    href={`/content/pages/${page().id}`}
                    class={buttonClass({ size: "small", variant: "confirm" })}
                  >
                    {t("pageEditor.openPage")}
                  </A>
                }
              >
                {t("pageEditor.beside")}
              </Alert>
            }
          >
            <PageEditor
              id={page().id}
              blog={blog()}
              beside={{
                ...props.beside,
                locale: page().shownLocale,
                address: address(),
                onSaved: (now) => {
                  const from = address();
                  if (now) setSlug(now);
                  props.beside.onSaved({ from, to: address() });
                },
                onTitle: props.onTitle,
              }}
            />
          </Show>
        )}
      </Show>
    </Show>
  );
}
