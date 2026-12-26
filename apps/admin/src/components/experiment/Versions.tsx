import { Badge } from "@platform/ui";
import { createQuery } from "@tanstack/solid-query";
import { createSignal, createUniqueId, For, type JSX, onCleanup, Show } from "solid-js";
import { errorMessage, t } from "../../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import { HERO_FIELDS } from "../../lib/experiments.ts";
import { homeDifferences } from "../../lib/home-diff.ts";
import { tenantKey } from "../../lib/me.ts";
import type { PreviewText } from "../../lib/preview-place.ts";
import { useMarkets, useThemeVersions } from "../../lib/queries.ts";
import { type TokenGroups, tokenGroups } from "../../lib/themes.ts";
import {
  PreviewFrame,
  previewLinkQuery,
  type Screen,
  ScreenSwitch,
  useWidth,
} from "../theme/Preview.tsx";

type Side = Schemas["Side"];
export const SIDES = ["control", "variant"] as const satisfies readonly Side[];

const LINK_FRESH_MS = 50 * 60_000;
const TWO_COLUMNS_FROM = 640;
const PART = { title: "heading", subtitle: "text", cta: "button" } as const;

type Frame =
  | { url: string; tokens?: TokenGroups; texts?: PreviewText[]; marketLocale?: string }
  | { missing: string }
  | undefined;

export const homeQuery = (enabled: boolean) => ({
  queryKey: tenantKey("home-live"),
  enabled,
  queryFn: () => unwrap(api.GET("/admin/v1/home", { params: { header: tenantHeader() } })),
});

const heroTexts = (hero: Schemas["HeroCopy"]): PreviewText[] =>
  HERO_FIELDS.flatMap((field) =>
    Object.entries(hero[field] ?? {}).map(([locale, text]) => ({
      id: "hero",
      part: PART[field],
      text,
      locale,
      changed: true,
    })),
  );

interface Compared {
  change: Schemas["ExperimentChange"];
  finished?: boolean;
  language?: string;
}

export function useFrames(test: () => Compared) {
  const change = () => test().change;
  const versions = useThemeVersions();
  const markets = useMarkets();
  const live = () => versions.data?.items.find((v) => v.active);
  const shop = createQuery(() => previewLinkQuery(live()?.id));
  const theme = createQuery(() => {
    const c = change();
    return previewLinkQuery(c.kind === "theme" ? c.revision_id : undefined);
  });
  const market = () => {
    const all = markets.data?.items ?? [];
    return all.find((m) => m.is_default) ?? all[0];
  };
  const home = createQuery(() => homeQuery(change().kind === "home"));
  const draft = () => {
    const [c, saved] = [change(), home.data?.draft];
    if (c.kind !== "home" || !saved) return undefined;
    const { hero, sections } = homeDifferences(c, saved);
    return hero || sections.length > 0 ? undefined : saved.id;
  };
  const spoken = createQuery(() => {
    const { language } = test();
    return {
      queryKey: tenantKey("home-preview", live()?.id, "language", language),
      enabled: Boolean(language && live()),
      queryFn: () =>
        unwrap(
          api.POST("/admin/v1/home/preview", {
            params: { header: tenantHeader() },
            body: { locale: language ?? "" },
          }),
        ),
      staleTime: LINK_FRESH_MS,
    };
  });
  const page = createQuery(() => {
    const [id, m] = [draft(), market()];
    return {
      queryKey: tenantKey("home-preview", id, m?.id, m?.default_locale),
      enabled: Boolean(id && m),
      queryFn: () =>
        unwrap(
          api.POST("/admin/v1/home/preview", {
            params: { header: tenantHeader() },
            body: { locale: m?.default_locale ?? "", market: m?.id },
          }),
        ),
      staleTime: LINK_FRESH_MS,
    };
  });

  const notKept = () => ({ missing: t("experiments.versions.notKept") });
  const shown = (link: { data?: { url: string }; error: unknown }): Frame => {
    if (link.data) return { url: link.data.url };
    if (test().finished && link.error instanceof ApiError) return notKept();
    return link.error ? { missing: errorMessage(link.error) } : undefined;
  };
  const inLanguage = (now: Frame): Frame => {
    if (!test().language || !now || !("url" in now)) return now;
    if (spoken.error instanceof ApiError && spoken.error.code === "no_domain")
      return { missing: t("experiments.setup.noMarket") };
    const there = shown(spoken);
    if (!there || !("url" in there)) return there;
    const url = new URL(there.url);
    url.search = new URL(now.url).search;
    return { url: url.href };
  };
  const current = (): Frame =>
    versions.data && !live()
      ? { missing: t("experiments.versions.noPicture") }
      : inLanguage(shown(shop));
  const changed = (more: Omit<Extract<Frame, { url: string }>, "url">): Frame => {
    const now = current();
    return now && "url" in now ? { ...now, ...more } : now;
  };
  const control = (): Frame => (test().finished ? notKept() : current());
  const variant = (): Frame => {
    const c = change();
    if (c.kind === "theme") return shown(theme);
    if (c.kind === "home") {
      if (!home.data || draft()) return shown(page);
      return test().finished ? notKept() : { missing: t("experiments.versions.noPicture") };
    }
    if (test().finished) return notKept();
    if (c.kind === "component") return { missing: t("experiments.versions.inTheme") };
    if (c.kind === "look") return changed({ tokens: tokenGroups(c.tokens) });
    const marketLocale = test().language ?? market()?.default_locale;
    return changed({ texts: heroTexts(c.hero), marketLocale });
  };
  return (side: Side) => (side === "control" ? control() : variant());
}

function Picture(props: { title: string; frame: Frame; screen: Screen; low: boolean }) {
  const [seen, setSeen] = createSignal(false);
  const watch = (el: Element) => {
    const eye = new IntersectionObserver(
      (entries) => entries.some((e) => e.isIntersecting) && setSeen(true),
      { rootMargin: "200px" },
    );
    eye.observe(el);
    onCleanup(() => eye.disconnect());
  };
  const missing = () => (props.frame && "missing" in props.frame ? props.frame.missing : undefined);
  const page = () => (props.frame && "url" in props.frame ? props.frame : undefined);
  return (
    <div
      ref={watch}
      class="overflow-hidden rounded-md border-b border-border bg-subtle"
      classList={{ "h-24": props.low, "h-72 @4xl:h-96": !props.low }}
    >
      <Show when={missing()}>
        {(why) => (
          <p class="grid h-full place-items-center px-6 text-center text-sm text-balance text-muted-foreground">
            {why()}
          </p>
        )}
      </Show>
      <Show when={seen() && page()}>
        {(p) => (
          <div inert>
            <PreviewFrame
              title={props.title}
              url={p().url}
              tokens={p().tokens}
              texts={p().texts}
              marketLocale={p().marketLocale}
              screen={props.screen}
            />
          </div>
        )}
      </Show>
    </div>
  );
}

export function VersionPair(
  props: Compared & { better?: Side; children?: (side: Side) => JSX.Element },
) {
  const id = createUniqueId();
  const frames = useFrames(() => props);
  const { width, measure } = useWidth();
  const wide = () => width() >= TWO_COLUMNS_FROM;
  const [chosen, setChosen] = createSignal<Screen>();
  const screen = () => chosen() ?? (wide() ? "computer" : "phone");
  const name = (side: Side) =>
    t(props.finished ? `experiments.versions.short.${side}` : `experiments.versions.${side}`);
  const noPictures = () =>
    SIDES.every((side) => {
      const frame = frames(side);
      return frame && "missing" in frame;
    });
  return (
    <section
      ref={measure}
      aria-label={t("experiments.compare.both")}
      class="flex min-w-0 flex-col gap-3"
    >
      <Show when={!noPictures()}>
        <ScreenSwitch value={screen()} onChange={setChosen} />
      </Show>
      <div class="grid gap-4" classList={{ "grid-cols-2": wide() }}>
        <For each={SIDES}>
          {(side) => (
            <section
              aria-labelledby={`${id}-${side}`}
              class="flex min-w-0 flex-col gap-3 rounded-lg border p-3"
              classList={{
                "border-border": props.better !== side,
                "border-success-600 ring-3 ring-success-50": props.better === side,
              }}
            >
              <Picture
                title={name(side)}
                frame={frames(side)}
                screen={screen()}
                low={noPictures()}
              />
              <div class="flex flex-col gap-1 px-1 pb-1">
                <div class="flex min-h-6 flex-wrap items-center gap-2">
                  <h3 id={`${id}-${side}`} class="text-sm font-semibold text-heading">
                    {name(side)}
                  </h3>
                  <Show when={props.better === side}>
                    <Badge tone="success">
                      {t(`experiments.versions.${props.finished ? "soldBetter" : "better"}`)}
                    </Badge>
                  </Show>
                </div>
                {props.children?.(side)}
              </div>
            </section>
          )}
        </For>
      </div>
    </section>
  );
}
