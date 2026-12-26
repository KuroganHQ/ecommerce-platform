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

export interface Obstacle {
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

export interface DirectGroup {
  id: string;
  at: string;
  wishes: string[];
  change?: DirectChange;
  stage: "proposed" | "live" | "undone" | "dropped" | "joined";
  before: { look: TokenGroups; home?: Home };
  published: Published;
}

export function useDirectChange() {
  const qc = useQueryClient();
  const look = useLook();
  const home = createQuery(() => ({
    queryKey: tenantKey("home"),
    queryFn: () => unwrap(api.GET("/admin/v1/home", { params: { header: tenantHeader() } })),
  }));
  const [groups, setGroups] = createSignal<readonly DirectGroup[]>([]);
  const [reload, setReload] = createSignal<Record<never, never>>();
  const [error, setError] = createSignal<unknown>();
  let here = true;
  onCleanup(() => {
    here = false;
  });
  const last = () => groups().at(-1);
  const proposed = createMemo(() => {
    const group = last();
    return group?.stage === "proposed" && group.change
      ? { ...group, change: group.change }
      : undefined;
  });
  const patch = (id: string, next: Partial<DirectGroup>) =>
    setGroups((all) => all.map((g) => (g.id === id ? { ...g, ...next } : g)));
  const saved = createMemo(() => tokenGroups(look.data?.tokens));
  const refresh = () => {
    const stale = ["look", "look-versions", "home", "home-versions", "theme-revision", "ai-usage"];
    return Promise.all(stale.map((key) => qc.invalidateQueries({ queryKey: tenantKey(key) })));
  };
  const settled = async () => {
    await refresh();
    setReload({});
  };

  const ask = async (wish: string): Promise<Answer> => {
    const shop = tenantId();
    const at = new Date().toISOString();
    const said = await unwrap(
      api.POST("/admin/v1/themes/ai-wishes", {
        params: { header: tenantHeader() },
        body: { wish },
      }),
    );
    if (said.answer === "needs_edit") return said.answer;
    await refresh();
    if (!here || shop !== tenantId()) return said.answer;
    setError(undefined);
    const waiting = proposed();
    const change = said.answer === "changes" ? directChange(said) : undefined;
    if (waiting && change)
      patch(waiting.id, {
        wishes: [...waiting.wishes, wish],
        change: together(waiting.change, change),
      });
    else
      setGroups((all) => [
        ...all,
        {
          id: crypto.randomUUID(),
          at,
          wishes: [wish],
          change,
          stage: "proposed",
          before: { look: saved(), home: home.data },
          published: {},
        },
      ]);
    return said.answer;
  };

  const publish = createMutation(() => ({
    mutationFn: async () => {
      const [group, liveLook, liveHome] = [proposed(), look.data, home.data];
      if (!group || !liveLook) return;
      const { id, change } = group;
      const header = tenantHeader();
      const published = { ...group.published };
      if (change.texts.length && liveHome && !published.home) {
        const page = withTexts(liveHome, change.texts);
        const saved = await unwrap(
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
            api.POST("/admin/v1/home/publish", { params: { header }, body: { draft: saved.id } }),
          );
        } catch (e) {
          await unwrap(api.DELETE("/admin/v1/home/draft", { params: { header } }));
          throw e;
        }
        published.home = await twoNewest("home");
        patch(id, { published });
      }
      if (Object.keys(change.look).length) {
        const { revision_id, version, tokens } = liveLook;
        await unwrap(
          api.POST("/admin/v1/themes/look", {
            params: { header },
            body: { revision_id, version, tokens: withChanges(tokenGroups(tokens), change.look) },
          }),
        );
        published.look = await twoNewest("look");
      }
      patch(id, { published, stage: "live" });
    },
    onMutate: () => setError(undefined),
    onError: (e: unknown) => setError(() => e),
    onSettled: settled,
  }));

  const undo = createMutation(() => ({
    mutationFn: async () => {
      const group = last();
      if (group?.stage !== "live") return;
      const left = { ...group.published };
      for (const kind of ["look", "home"] as const) {
        const versions = left[kind];
        if (!versions) continue;
        if ((await versionsOf[kind]())[0]?.id !== versions.now) throw new Error("overtaken");
        await restore[kind](versions.before);
        delete left[kind];
        patch(group.id, { published: { ...left } });
      }
      patch(group.id, { stage: "undone" });
    },
    onMutate: () => setError(undefined),
    onError: (e: unknown) => setError(() => e),
    onSettled: settled,
  }));

  const language = () => proposed()?.change.texts[0]?.locale;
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
    groups,
    proposed,
    canUndo: () => {
      const group = last();
      return group?.stage === "live" && Boolean(group.published.look || group.published.home);
    },
    failure: () => {
      const e = error();
      if (!e) return undefined;
      return e instanceof Error && e.message === "overtaken"
        ? t("themes.direct.overtaken")
        : refusal(e);
    },
    publishing: () => publish.isPending,
    undoing: () => undo.isPending,
    ask,
    publish: () => publish.mutate(),
    undo: () => undo.mutate(),
    drop: (stage: "dropped" | "joined") => {
      const group = proposed();
      if (group) patch(group.id, { stage });
      setError(undefined);
      setReload({});
    },
    clear: () => setGroups([]),
    obstacle: createMemo(() => obstacle(proposed()?.change, look.data, home.data)),
    url: () => link.data?.url,
    hasTexts: () => Boolean(language()),
    preview: (today: boolean) => {
      const change = today ? undefined : proposed()?.change;
      return {
        tokens: withChanges(saved(), change?.look ?? {}),
        texts: shownTexts(change?.texts ?? []),
        marketLocale: language(),
        reload: reload(),
      };
    },
    show: () => setReload({}),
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

export function Changes(props: { group: DirectGroup; change: DirectChange }) {
  const now = (key: string) => {
    const [group = "colors", name = ""] = key.split(".");
    return props.group.before.look[group as "colors"][name] ?? "";
  };
  const home = () => props.group.before.home;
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
