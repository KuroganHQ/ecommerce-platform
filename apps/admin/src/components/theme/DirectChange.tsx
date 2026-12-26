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

export interface DirectGroup {
  id: string;
  at: string;
  wishes: string[];
  change?: DirectChange;
  stage: "proposed" | "live" | "undone" | "dropped" | "joined" | "asToday";
  before: { look: TokenGroups; home?: Home };
  made?: Schemas["PublishedChange"];
}

const LEFT = new Set<DirectGroup["stage"]>(["dropped", "joined"]);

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
  const presence = usePresence();
  const last = () => groups().findLast((group) => group.change && !LEFT.has(group.stage));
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

  const ask = async (wish: string): Promise<Answer | undefined> => {
    const here = presence();
    const at = new Date().toISOString();
    const waiting = proposed();
    const said = await unwrap(
      api.POST("/admin/v1/themes/ai-wishes", {
        params: { header: tenantHeader() },
        body: { wish, waiting: waiting?.change },
      }),
    ).catch((e: unknown) => {
      if (!here()) return undefined;
      if (!waiting || !shopChanged(e)) throw e;
      patch(waiting.id, { wishes: [...waiting.wishes, wish] });
      setError(() => e);
      return undefined;
    });
    if (!said || !here()) return undefined;
    if (said.answer === "needs_edit") return said.answer;
    await refresh();
    if (!here()) return undefined;
    setError(undefined);
    const { answer, ...sorted } = said;
    const change = "made_for" in sorted ? sorted : undefined;
    if (waiting && answer !== "no_change") {
      const wishes = [...waiting.wishes, wish];
      patch(waiting.id, { wishes, change, stage: change ? "proposed" : "asToday" });
      setReload({});
    } else
      setGroups((all) => [
        ...all,
        {
          id: crypto.randomUUID(),
          at,
          wishes: [wish],
          change,
          stage: "proposed",
          before: { look: saved(), home: home.data },
        },
      ]);
    return answer;
  };

  const act = () => {
    presence.moveOn();
    setError(undefined);
    return { here: presence() };
  };
  const fail = (e: unknown, _: unknown, context: ReturnType<typeof act> | undefined) => {
    if (context?.here()) setError(() => e);
  };
  const publish = createMutation(() => ({
    mutationFn: (group: { id: string; change: DirectChange }) =>
      unwrap(
        api.POST("/admin/v1/themes/direct-changes", {
          params: { header: tenantHeader() },
          body: group.change,
        }),
      ),
    onMutate: act,
    onSuccess: (made: Schemas["PublishedChange"], { id }) => patch(id, { made, stage: "live" }),
    onError: fail,
    onSettled: settled,
  }));

  const undo = createMutation(() => ({
    mutationFn: ({ made }: { id: string; made: Schemas["PublishedChange"] }) =>
      unwrap(
        api.POST("/admin/v1/themes/direct-changes/undo", {
          params: { header: tenantHeader() },
          body: made,
        }),
      ),
    onMutate: act,
    onSuccess: (_: unknown, { id }) => patch(id, { stage: "undone" }),
    onError: fail,
    onSettled: settled,
  }));

  const language = () => proposed()?.change.texts[0]?.locale;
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
  const published = () => {
    const group = last();
    return group?.stage === "live" && group.made ? { id: group.id, made: group.made } : undefined;
  };
  return {
    groups,
    last,
    proposed,
    canUndo: () => Boolean(published()),
    failure: () => {
      const e = error();
      if (!e || (shopChanged(e) && proposed())) return undefined;
      return shopChanged(e) ? t("themes.direct.overtaken") : refusal(e);
    },
    busy: () => publish.isPending || undo.isPending,
    publishing: () => publish.isPending,
    undoing: () => undo.isPending,
    presence,
    ask,
    publish: () => {
      const group = proposed();
      if (group) publish.mutate(group);
    },
    undo: () => {
      const group = published();
      if (group) undo.mutate(group);
    },
    drop: (stage: "dropped" | "joined") => {
      const group = proposed();
      if (!group) return;
      patch(group.id, { stage });
      setError(undefined);
      setReload({});
    },
    take: () => {
      const group = proposed();
      presence.moveOn();
      setGroups((all) => all.filter((g) => g.id !== group?.id));
      setError(undefined);
      return group?.wishes ?? [];
    },
    clear: () => {
      presence.moveOn();
      setGroups([]);
      setError(undefined);
    },
    obstacle: createMemo(() =>
      proposed() && shopChanged(error())
        ? outdated()
        : obstacle(proposed()?.change, look.data, home.data),
    ),
    url: () => link.data?.url,
    hasTexts: () => Boolean(language()),
    preview: (today: boolean) => {
      const change = today ? undefined : proposed()?.change;
      return {
        tokens: withChanges(saved(), change ? lookOf(change) : {}),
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
