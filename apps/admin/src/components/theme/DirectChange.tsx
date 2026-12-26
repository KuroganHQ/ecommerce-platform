import { Alert, Button, Icon, linkClass } from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createMemo, createSignal, For, type JSX, Show } from "solid-js";
import { contentLocales, languageInText, languageName, t } from "../../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import { refusal } from "../../lib/content-api.ts";
import {
  alsoShownIn,
  type DirectChange,
  type HomeText,
  lookOf,
  madeForNow,
  shownTexts,
  textNow,
} from "../../lib/direct-change.ts";
import { type Home, sectionForm } from "../../lib/home-page.ts";
import { hardToRead, withChanges } from "../../lib/look.ts";
import { tenantKey } from "../../lib/me.ts";
import { usePresence } from "../../lib/presence.ts";
import { useLook } from "../../lib/queries.ts";
import { fontName, type TokenGroups, tokenGroups } from "../../lib/themes.ts";
import { nameOf } from "../home/names.ts";
import { Swatches, valueName } from "./LookFields.tsx";
import { previewLinkQuery } from "./Preview.tsx";

export type Answer = Schemas["AiThemeWishAnswer"]["answer"];

const PARTS = { heading: "homePage.title", text: "homePage.text", button: "homePage.cta" } as const;

const shopChanged = (e: unknown) => e instanceof ApiError && e.code === "shop_changed";

interface Obstacle {
  text: string;
  again?: boolean;
  href?: string;
  label?: string;
}

const outdated = (): Obstacle => ({ text: t("themes.direct.outdated"), again: true });

function obstacle(
  change: DirectChange | undefined,
  look: Schemas["LookEditor"] | undefined,
  home: Home | undefined,
): Obstacle | undefined {
  if (!change || !look) return undefined;
  if (home && !madeForNow(change, look, home)) return outdated();
  const live = tokenGroups(look.tokens);
  const values = lookOf(change);
  const changesLook = Object.keys(values).length > 0;
  if (changesLook && look.theme_test)
    return {
      text: t("look.locked", { name: look.theme_test.name }),
      href: `/experiments/${look.theme_test.id}`,
      label: t("homePage.openTest"),
    };
  const hero = change.texts.some((text) => text.section === "hero") && home?.hero_test;
  const test = hero || (change.texts.length > 0 && home?.home_test);
  if (test)
    return {
      text: t(hero ? "errors.hero_test_running" : "errors.home_test_running"),
      href: `/experiments/${test.id}`,
      label: t("homePage.openTest"),
    };
  const [pair] = hardToRead(withChanges(live, values), live, look.contrast);
  if (pair)
    return {
      text: t("themes.direct.hardToRead", {
        text: valueName(`colors.${pair.text}`),
        on: valueName(`colors.${pair.on}`),
      }),
    };
  return undefined;
}

export function useDirectChange() {
  const qc = useQueryClient();
  const look = useLook();
  const home = createQuery(() => ({
    queryKey: tenantKey("home"),
    queryFn: () => unwrap(api.GET("/admin/v1/home", { params: { header: tenantHeader() } })),
  }));
  const [change, setChange] = createSignal<DirectChange>();
  const [wishes, setWishes] = createSignal<string[]>([]);
  const [stage, setStage] = createSignal<"proposed" | "live" | "undone">("proposed");
  const [made, setMade] = createSignal<Schemas["PublishedChange"]>();
  const [reload, setReload] = createSignal<Record<never, never>>();
  const [error, setError] = createSignal<unknown>();
  const presence = usePresence();
  const refresh = () => {
    const stale = ["look", "look-versions", "home", "home-versions", "theme-revision"];
    return Promise.all(stale.map((key) => qc.invalidateQueries({ queryKey: tenantKey(key) })));
  };

  const waiting = () => (stage() === "proposed" ? change() : undefined);
  const forget = () => {
    setChange(undefined);
    setStage("proposed");
    setMade(undefined);
    setError(undefined);
  };
  const drop = () => {
    presence.moveOn();
    forget();
  };

  const ask = async (wish: string): Promise<Answer | undefined> => {
    const here = presence();
    const goesOnFrom = waiting();
    const said = await unwrap(
      api.POST("/admin/v1/themes/ai-wishes", {
        params: { header: tenantHeader() },
        body: { wish, waiting: goesOnFrom },
      }),
    ).catch((e: unknown) => {
      if (!here()) return undefined;
      if (!shopChanged(e)) throw e;
      setWishes((before) => [...before, wish]);
      setError(() => e);
      return undefined;
    });
    if (!said || !here()) return undefined;
    if (said.answer !== "needs_edit") await refresh();
    if (!here()) return undefined;
    if (said.answer === "changes") {
      const { answer: _, ...next } = said;
      setWishes((before) => (goesOnFrom ? [...before, wish] : [wish]));
      setMade(undefined);
      setError(undefined);
      setChange(next);
      setStage("proposed");
      if (goesOnFrom) setReload({});
    }
    if (said.answer === "as_today") forget();
    return said.answer;
  };

  const settled = async () => {
    await refresh();
    setReload({});
  };
  const publish = createMutation(() => ({
    mutationFn: (body: DirectChange) =>
      unwrap(
        api.POST("/admin/v1/themes/direct-changes", { params: { header: tenantHeader() }, body }),
      ),
    onMutate: () => {
      presence.moveOn();
      setError(undefined);
    },
    onSuccess: (now: Schemas["PublishedChange"]) => {
      setMade(now);
      setStage("live");
    },
    onError: (e: unknown) => setError(() => e),
    onSettled: settled,
  }));
  const undo = createMutation(() => ({
    mutationFn: (body: Schemas["PublishedChange"]) =>
      unwrap(
        api.POST("/admin/v1/themes/direct-changes/undo", {
          params: { header: tenantHeader() },
          body,
        }),
      ),
    onMutate: () => {
      presence.moveOn();
      setError(undefined);
    },
    onSuccess: () => {
      setMade(undefined);
      setStage("undone");
    },
    onError: (e: unknown) => setError(() => e),
    onSettled: settled,
  }));

  const saved = createMemo(() => tokenGroups(look.data?.tokens));
  const before = createMemo<{ look: TokenGroups; home?: Home }>(
    (seen) => (stage() === "proposed" ? { look: saved(), home: home.data } : seen),
    { look: saved() },
  );
  const language = () => waiting()?.texts[0]?.locale;
  const link = createQuery(() => {
    const locale = language();
    if (!locale) return previewLinkQuery(look.data?.revision_id);
    return {
      queryKey: tenantKey(
        "home-text-preview",
        locale,
        look.data?.revision_id,
        home.data?.revision.live,
      ),
      enabled: Boolean(look.data && home.data),
      queryFn: async () => {
        const { url } = await unwrap(
          api.POST("/admin/v1/home/preview", {
            params: { header: tenantHeader() },
            body: { locale, live: true },
          }),
        );
        return { id: undefined, url };
      },
      staleTime: 50 * 60_000,
    };
  });
  return {
    change,
    stage,
    look,
    home,
    error,
    before,
    wish: () => wishes().join("\n"),
    busy: () => publish.isPending || undo.isPending,
    publishing: () => publish.isPending,
    undoing: () => undo.isPending,
    presence,
    ask,
    publish: () => {
      const body = waiting();
      if (body) publish.mutate(body);
    },
    undo: () => {
      const body = made();
      if (body) undo.mutate(body);
    },
    canUndo: () => Boolean(made()),
    drop,
    obstacle: createMemo(() =>
      waiting() && shopChanged(error()) ? outdated() : obstacle(waiting(), look.data, home.data),
    ),
    preview: () => {
      const now = waiting();
      return {
        url: link.data?.url,
        tokens: withChanges(saved(), now ? lookOf(now) : {}),
        texts: shownTexts(now?.texts ?? []),
        marketLocale: language(),
        reload: reload(),
      };
    },
  };
}

export type Direct = ReturnType<typeof useDirectChange>;

function Row(props: { name: string; before: JSX.Element; after: JSX.Element }) {
  return (
    <li class="flex flex-col gap-0.5 py-2 text-sm">
      <span class="text-muted-foreground">{props.name}</span>
      <span class="flex flex-wrap items-center gap-x-2 gap-y-1 wrap-anywhere">
        <span class="sr-only">{t("themes.direct.now")}</span>
        <span class="inline-flex items-center gap-1.5">{props.before}</span>
        <span aria-hidden="true">→</span>
        <span class="sr-only">{t("themes.direct.new")}</span>
        <strong class="inline-flex items-center gap-1.5 font-semibold text-heading">
          {props.after}
        </strong>
      </span>
    </li>
  );
}

function Value(props: { of: string; value: string }) {
  return (
    <>
      <Show when={props.of.startsWith("colors.")}>
        <Swatches colors={[props.value]} />
      </Show>
      {props.of.startsWith("fonts.") ? fontName(props.value) : props.value}
    </>
  );
}

function Changes(props: { direct: Direct; change: DirectChange }) {
  const now = (key: string) => {
    const [group = "colors", name = ""] = key.split(".");
    return props.direct.before().look[group as "colors"][name] ?? "";
  };
  const home = () => props.direct.before().home;
  const place = (text: HomeText) => {
    const section = home()?.sections.find((s) => s.id === text.section);
    const name = section ? nameOf(sectionForm(section), contentLocales()) : t("homePage.hero");
    const languages = Object.keys(home()?.standard.title ?? {});
    const language = languages.length > 1 ? ` (${languageName(text.locale)})` : "";
    return `${name}, ${t(PARTS[text.part])}${language}`;
  };
  const said = (text: HomeText) => {
    const page = home();
    const old = page && textNow(page, text);
    return old ? t("themes.presets.quoted", { text: old }) : t("themes.direct.usual");
  };
  const alsoIn = (text: HomeText) => {
    const page = home();
    return page ? alsoShownIn(page, text).map(languageInText).join(", ") : "";
  };
  return (
    <ul class="divide-y divide-border" aria-label={t("themes.direct.changes")}>
      <For each={Object.entries(lookOf(props.change))}>
        {([key, value]) => (
          <Row
            name={valueName(key)}
            before={<Value of={key} value={now(key)} />}
            after={<Value of={key} value={value} />}
          />
        )}
      </For>
      <For each={props.change.texts}>
        {(text) => (
          <>
            <Row
              name={place(text)}
              before={said(text)}
              after={t("themes.presets.quoted", { text: text.text })}
            />
            <Show when={alsoIn(text)}>
              {(languages) => (
                <li class="py-2 text-xs text-muted-foreground">
                  {t("themes.direct.alsoIn", { languages: languages() })}
                </li>
              )}
            </Show>
          </>
        )}
      </For>
    </ul>
  );
}

export function DirectAnswer(props: {
  direct: Direct;
  change: DirectChange;
  onFull?: () => void;
  onAgain: () => void;
  starting: boolean;
}) {
  const d = props.direct;
  const failure = () => {
    const e = d.error();
    if (!e || (shopChanged(e) && d.stage() === "proposed")) return undefined;
    return shopChanged(e) ? t("themes.direct.overtaken") : refusal(e);
  };
  const full = (main: boolean) => (
    <Show when={props.onFull}>
      {(start) => (
        <Button
          variant={main ? "confirm" : "default"}
          category={main ? "primary" : "tertiary"}
          loading={props.starting}
          disabled={d.busy()}
          onClick={() => start()()}
        >
          {t("themes.direct.full")}
        </Button>
      )}
    </Show>
  );
  return (
    <div class="flex flex-col gap-3">
      <p role="status" class="text-sm">
        <Show when={d.stage() === "live"} fallback={t(`themes.direct.${d.stage()}`)}>
          <span class="inline-flex items-start gap-1.5 text-success-700">
            <Icon name="check-circle" class="mt-0.5 text-success-600" />
            {t("themes.direct.live")}
          </span>
        </Show>
      </p>
      <Show when={d.stage() !== "undone"}>
        <Changes direct={d} change={props.change} />
      </Show>
      <Show when={failure()}>{(text) => <Alert tone="error">{text()}</Alert>}</Show>
      <Show when={d.stage() === "proposed"}>
        <Show
          when={d.obstacle()}
          fallback={
            <div class="flex flex-wrap gap-2">
              <Button
                variant="confirm"
                loading={d.publishing()}
                disabled={props.starting}
                onClick={d.publish}
              >
                {t("themes.direct.publish")}
              </Button>
              {full(false)}
              <Button category="tertiary" disabled={d.busy() || props.starting} onClick={d.drop}>
                {t("themes.ai.discard")}
              </Button>
            </div>
          }
        >
          {(o) => (
            <>
              <Alert tone="warning" live>
                {o().text}{" "}
                <Show when={o().href}>
                  {(href) => (
                    <A href={href()} class={linkClass}>
                      {o().label}
                    </A>
                  )}
                </Show>
              </Alert>
              <div class="flex flex-wrap gap-2">
                <Show
                  when={!o().again}
                  fallback={
                    <Button variant="confirm" disabled={props.starting} onClick={props.onAgain}>
                      {t("themes.direct.again")}
                    </Button>
                  }
                >
                  {full(!o().href)}
                </Show>
                <Button category="tertiary" disabled={props.starting} onClick={d.drop}>
                  {t("themes.ai.discard")}
                </Button>
              </div>
            </>
          )}
        </Show>
      </Show>
      <Show when={d.stage() === "live" && d.canUndo()}>
        <div>
          <Button icon="undo" loading={d.undoing()} onClick={d.undo}>
            {t("themes.direct.undo")}
          </Button>
        </div>
      </Show>
    </div>
  );
}
