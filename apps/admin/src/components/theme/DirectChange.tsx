import { Alert, Button, Icon, linkClass } from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createMemo, createSignal, For, type JSX, onCleanup, Show } from "solid-js";
import { contentLocales, languageInText, languageName, t } from "../../i18n/index.ts";
import { api, type Schemas, tenantHeader, tenantId, unwrap } from "../../lib/api.ts";
import { refusal } from "../../lib/content-api.ts";
import {
  alsoShownIn,
  type DirectChange,
  directChange,
  type HomeText,
  shownTexts,
  textNow,
  together,
  withTexts,
} from "../../lib/direct-change.ts";
import { type Home, heroInput, sectionForm, sectionInput } from "../../lib/home-page.ts";
import { hardToRead, withChanges } from "../../lib/look.ts";
import { tenantKey } from "../../lib/me.ts";
import { useLook } from "../../lib/queries.ts";
import { fontName, type TokenGroups, tokenGroups } from "../../lib/themes.ts";
import { nameOf } from "../home/names.ts";
import { Swatches, valueName } from "./LookFields.tsx";
import { previewLinkQuery } from "./Preview.tsx";

export type Answer = Schemas["AiThemeWishAnswer"]["answer"];
interface Published {
  look?: { now: string; before: string };
  home?: { now: string; before: string };
}

const PARTS = { heading: "homePage.title", text: "homePage.text", button: "homePage.cta" } as const;

const versionsOf = {
  look: async () =>
    (
      await unwrap(
        api.GET("/admin/v1/themes/look/versions", { params: { header: tenantHeader() } }),
      )
    ).items,
  home: async () =>
    (await unwrap(api.GET("/admin/v1/home/versions", { params: { header: tenantHeader() } })))
      .items,
};
const restore = {
  look: (id: string) =>
    unwrap(
      api.POST("/admin/v1/themes/look/versions/{id}/restore", {
        params: { header: tenantHeader(), path: { id } },
      }),
    ),
  home: (id: string) =>
    unwrap(
      api.POST("/admin/v1/home/versions/{id}/restore", {
        params: { header: tenantHeader(), path: { id } },
      }),
    ),
};

async function twoNewest(kind: keyof typeof versionsOf) {
  const [now, before] = await versionsOf[kind]();
  return now && before ? { now: now.id, before: before.id } : undefined;
}

interface Obstacle {
  text: string;
  href?: string;
  label?: string;
}

function obstacle(
  change: DirectChange | undefined,
  look: Schemas["LookEditor"] | undefined,
  home: Home | undefined,
): Obstacle | undefined {
  if (!change || !look) return undefined;
  const live = tokenGroups(look.tokens);
  const changesLook = Object.keys(change.look).length > 0;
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
  if (change.texts.length > 0 && home?.draft)
    return {
      text: t("themes.direct.draftWaits"),
      href: "/home-page",
      label: t("themes.direct.openHome"),
    };
  const [pair] = hardToRead(withChanges(live, change.look), live, look.contrast);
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
  const [published, setPublished] = createSignal<Published>({});
  const [reload, setReload] = createSignal<Record<never, never>>();
  const [error, setError] = createSignal<unknown>();
  let here = true;
  onCleanup(() => {
    here = false;
  });
  const refresh = () => {
    const stale = ["look", "look-versions", "home", "home-versions", "theme-revision"];
    return Promise.all(stale.map((key) => qc.invalidateQueries({ queryKey: tenantKey(key) })));
  };

  const ask = async (wish: string): Promise<Answer> => {
    const shop = tenantId();
    const said = await unwrap(
      api.POST("/admin/v1/themes/ai-wishes", {
        params: { header: tenantHeader() },
        body: { wish },
      }),
    );
    if (said.answer !== "changes" || !here || shop !== tenantId()) return said.answer;
    const waiting = stage() === "proposed" ? change() : undefined;
    const next = directChange(said);
    setChange(waiting ? together(waiting, next) : next);
    setWishes((before) => (waiting ? [...before, wish] : [wish]));
    setStage("proposed");
    setError(undefined);
    await refresh();
    return said.answer;
  };

  const publish = createMutation(() => ({
    mutationFn: async () => {
      const [now, liveLook, liveHome] = [change(), look.data, home.data];
      if (!now || !liveLook) return;
      const header = tenantHeader();
      const done: Published = {};
      if (now.texts.length && liveHome) {
        const page = withTexts(liveHome, now.texts);
        const { id } = await unwrap(
          api.PUT("/admin/v1/home/draft", {
            params: { header },
            body: {
              hero: heroInput(page.hero),
              sections: page.sections.map(sectionInput),
              winner_since: liveHome.winner_since,
              revision: liveHome.revision,
            },
          }),
        );
        try {
          await unwrap(
            api.POST("/admin/v1/home/publish", { params: { header }, body: { draft: id } }),
          );
        } catch (e) {
          await unwrap(api.DELETE("/admin/v1/home/draft", { params: { header } }));
          throw e;
        }
        done.home = await twoNewest("home");
        setPublished((p) => ({ ...p, ...done }));
        setChange({ ...now, texts: [] });
      }
      if (Object.keys(now.look).length) {
        const { revision_id, version, tokens } = liveLook;
        await unwrap(
          api.POST("/admin/v1/themes/look", {
            params: { header },
            body: { revision_id, version, tokens: withChanges(tokenGroups(tokens), now.look) },
          }),
        );
        done.look = await twoNewest("look");
      }
      setPublished((p) => ({ ...p, ...done }));
      setChange(now);
      setStage("live");
    },
    onMutate: () => setError(undefined),
    onError: (e: unknown) => setError(() => e),
    onSettled: async () => {
      await refresh();
      setReload({});
    },
  }));

  const undo = createMutation(() => ({
    mutationFn: async () => {
      for (const kind of ["look", "home"] as const) {
        const versions = published()[kind];
        if (!versions) continue;
        if ((await versionsOf[kind]())[0]?.id !== versions.now) throw new Error("overtaken");
        await restore[kind](versions.before);
        setPublished((p) => ({ ...p, [kind]: undefined }));
      }
      setStage("undone");
    },
    onMutate: () => setError(undefined),
    onError: (e: unknown) => setError(() => e),
    onSettled: async () => {
      await refresh();
      setReload({});
    },
  }));

  const saved = createMemo(() => tokenGroups(look.data?.tokens));
  const proposed = () => (stage() === "proposed" ? change() : undefined);
  const before = createMemo<{ look: TokenGroups; home?: Home }>(
    (seen) => (stage() === "proposed" ? { look: saved(), home: home.data } : seen),
    { look: saved() },
  );
  const language = () => proposed()?.texts[0]?.locale;
  const link = createQuery(() => {
    const locale = language();
    if (!locale) return previewLinkQuery(look.data?.revision_id);
    return {
      queryKey: tenantKey("home-text-preview", locale, home.data?.revision.live),
      enabled: Boolean(home.data),
      queryFn: async () => {
        const { url } = await unwrap(
          api.POST("/admin/v1/home/preview", {
            params: { header: tenantHeader() },
            body: { locale },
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
    ask,
    publish: () => publish.mutate(),
    undo: () => undo.mutate(),
    canUndo: () => Boolean(published().look || published().home),
    drop: () => {
      setChange(undefined);
      setStage("proposed");
      setPublished({});
      setError(undefined);
    },
    obstacle: createMemo(() => obstacle(proposed(), look.data, home.data)),
    preview: () => ({
      url: link.data?.url,
      tokens: withChanges(saved(), proposed()?.look ?? {}),
      texts: shownTexts(proposed()?.texts ?? []),
      marketLocale: language(),
      reload: reload(),
    }),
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
      <For each={Object.entries(props.change.look)}>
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
  starting: boolean;
}) {
  const d = props.direct;
  const failure = () => {
    const e = d.error();
    if (!e) return undefined;
    return e instanceof Error && e.message === "overtaken"
      ? t("themes.direct.overtaken")
      : refusal(e);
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
                {full(!o().href)}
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
