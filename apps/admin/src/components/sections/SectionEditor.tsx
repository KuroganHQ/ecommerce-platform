import {
  Alert,
  Badge,
  Button,
  buttonClass,
  Card,
  Collapse,
  ConfirmDialog,
  Icon,
  linkClass,
  Menu,
  SegmentedControl,
  SelectField,
  showToast,
} from "@platform/ui";
import { A, useBeforeLeave, useNavigate } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import {
  type Accessor,
  createComputed,
  createEffect,
  createMemo,
  createSignal,
  For,
  type JSX,
  on,
  onCleanup,
  Show,
  untrack,
} from "solid-js";
import { formatDateTime, languageName, t } from "../../i18n/index.ts";
import { useAiUsage } from "../../lib/ai.ts";
import { ApiError } from "../../lib/api.ts";
import { autosave, type SaveState } from "../../lib/autosave.ts";
import type { Moved } from "../../lib/beside.ts";
import { pictureOf, placeProblem, untranslatedAt, valueAt } from "../../lib/component-form.ts";
import { refusal } from "../../lib/content-api.ts";
import { blockSentAs, moveItem } from "../../lib/content-form.ts";
import {
  blankSection,
  componentOf,
  componentSection,
  heroForm,
  heroInput,
  type InShop,
  inShop,
  liveChanges,
  MAX_CATEGORIES,
  MAX_PRODUCTS,
  MAX_SECTIONS,
  MOST,
  overtakes,
  type PageForm,
  type Place,
  pageForm,
  type Revision,
  refusedPlace,
  type SectionForm,
  sameHero,
  sameRevision,
  sectionInput,
  TEXT_LIMITS,
  textProblem,
  untranslated,
} from "../../lib/home-page.ts";
import { tenantKey, useMembership } from "../../lib/me.ts";
import {
  type Elsewhere,
  fieldAt,
  type PageTitle,
  type PreviewPlace,
  previewTexts,
} from "../../lib/preview-place.ts";
import { useMarkets } from "../../lib/queries.ts";
import type {
  Loaded,
  PublishWhen,
  SectionDocument,
  SectionKind,
  Version,
} from "../../lib/section-document.ts";
import { ActionButton } from "../ActionButton.tsx";
import { assetsQuery } from "../ContentAsset.tsx";
import { type BesidePlace, EditorBeside, sameEditor } from "../home/EditorBeside.tsx";
import {
  componentName,
  detailOf,
  headingOf,
  kindOf,
  nameOf as sectionName,
  sectionsOf,
  typeName,
} from "../home/names.ts";
import { HeroFields, SectionFields } from "../home/SectionFields.tsx";
import { Jumps, jumpTo } from "../Jumps.tsx";
import { QueryState } from "../Page.tsx";
import { RowMenu } from "../Row.tsx";
import { SaveBar } from "../SaveBar.tsx";
import { PreviewFrame } from "../theme/Preview.tsx";

interface Picture {
  url: string;
  market: string | undefined;
}

const PAGES = {
  home: "/home-page",
  page: "/content/pages",
  post: "/content/blog",
  category: "/categories",
  theme: "/themes",
} as const;
type Pointed = Exclude<Elsewhere, { kind: "logo" } | { kind: "menu" }>;
interface Advice {
  why?: string;
  link?: { href: string; label: string; state?: { aiPrompt: string } };
}
const pageOf = (place: Pointed) =>
  place.kind === "product" ? `/products/${place.id}` : PAGES[place.kind];
const LINK_FRESH_MS = 50 * 60_000;
const sameList = (a: string[], b: string[]) => a.join() === b.join();
const codeOf = (e: unknown) => (e instanceof ApiError ? e.code : undefined);
const overtaken = (e: unknown) =>
  codeOf(e) === "home_draft_changed" || codeOf(e) === "hero_winner_newer";
interface Slots {
  above?: JSX.Element;
  actions?: (editor: {
    publish: (when?: PublishWhen) => void;
    publishing: () => PublishWhen | undefined;
    off: () => boolean;
  }) => JSX.Element;
}

export function SectionEditor(props: { doc: SectionDocument } & Slots) {
  const doc = untrack(() => props.doc);
  const opened = createQuery(() => ({
    queryKey: tenantKey(doc.name),
    queryFn: doc.read,
    staleTime: Number.POSITIVE_INFINITY,
    gcTime: 0,
  }));
  return (
    <Show when={opened.data} fallback={<QueryState query={opened}>{() => null}</QueryState>}>
      {(data) => (
        <Editor doc={doc} start={untrack(data)} above={props.above} actions={props.actions} />
      )}
    </Show>
  );
}

function Editor(props: { doc: SectionDocument; start: Loaded } & Slots) {
  const { start, doc } = untrack(() => props);
  const previewKey = tenantKey(`${doc.name}-preview`);
  const versionsKey = tenantKey(`${doc.name}-versions`);
  const listKey = tenantKey("content-pages");
  const qc = useQueryClient();
  const navigate = useNavigate();
  const { can } = useMembership();
  const markets = useMarkets();
  const versions = createQuery(() => ({
    queryKey: versionsKey,
    queryFn: doc.versions,
  }));

  const [server, setServer] = createSignal(start);
  const [form, setForm] = createSignal(pageForm(start.draft ?? start));
  const [revision, setRevision] = createSignal(start.revision);
  const [drawn, setDrawn] = createSignal(inShop(start.current));
  createComputed(() => doc.draws?.(drawn()));
  const [unpublished, setUnpublished] = createSignal(Boolean(start.draft));
  const [state, setState] = createSignal<SaveState>({ at: "saved" });
  const [refused, setRefused] = createSignal<unknown>();
  const [unsaved, setUnsaved] = createSignal(false);
  const [theirs, setTheirs] = createSignal<Loaded>();
  let winnerSince = start.winner_since;
  let storedHero = form().hero;
  let open = true;

  const load = (home: Loaded) => {
    setServer(home);
    setForm(pageForm(home.draft ?? home));
    setRevision(home.revision);
    setDrawn(inShop(home.current));
    setUnpublished(Boolean(home.draft));
    setTheirs(undefined);
    winnerSince = home.winner_since;
    storedHero = form().hero;
  };
  const takeOver = (at: InShop) => {
    setDrawn(inShop(at));
    setRevision({ ...revision(), ...inShop(at) });
  };
  const loadContent = (home: Loaded) => {
    const at = drawn();
    load(home);
    takeOver(at);
  };
  const wrote = (now: Revision) => {
    setRevision(now);
    void qc.invalidateQueries({ queryKey: listKey });
  };
  const put = async (page: PageForm) => {
    const { hero_test, hero } = server();
    const ownHero = page.hero && heroInput(page.hero);
    const id = await doc.save({
      hero: hero_test ? hero : ownHero,
      sections: page.sections.map(sectionInput),
      winner_since: winnerSince,
      revision: revision(),
    });
    wrote({ ...revision(), draft: id });
    storedHero = hero_test && hero ? heroForm(hero) : page.hero;
    setUnpublished(true);
  };
  const save = async (page: PageForm) => {
    try {
      await put(page);
    } catch (e) {
      if (codeOf(e) !== "hero_test_running") throw e;
      setServer(await doc.read());
      if (!server().hero_test) throw e;
      await put(page);
    }
    void look();
  };
  const look = async (accepted = false) => {
    const asked = revision();
    const now = await doc.read().catch(() => undefined);
    if (!now || saver.dirty() || !sameRevision(revision(), asked)) return;
    if (accepted && !changed()) return loadContent(now);
    if (overtakes(now.current, asked)) return setTheirs(now);
    const waited = heroUnsaved();
    setServer(now);
    setTheirs(undefined);
    if (waited && !now.hero_test) saver.change(form());
  };
  const notDrawn = () => liveChanges({ ...server().current, ...drawn() }, server().current);
  const news = () => [...new Set([...liveChanges(revision(), server().current), ...notDrawn()])];
  const whatChanged = () => {
    const { published_at: at } = server().current;
    const date = at ? formatDateTime(at) : "";
    return news()
      .map((change) =>
        change === "content"
          ? t("homePage.oldDraft")
          : t(`pageEditor.meanwhile.${change}`, { date }),
      )
      .join(" ");
  };
  const failed = (error: unknown) => {
    setUnsaved(false);
    setRefused(() => error);
    setState({ at: "refused", error });
    if (overtaken(error)) void doc.read().then(setTheirs, () => {});
    if (["hero_test_running", "home_test_running"].includes(codeOf(error) ?? ""))
      void doc.read().then(setServer, () => {});
  };
  const saver = autosave<PageForm>({
    save,
    stops: overtaken,
    show: (now) => {
      setState(now);
      if (now.at === "saved") setRefused(undefined);
      if (now.at === "refused") {
        failed(now.error);
        setUnsaved(true);
      }
    },
  });

  const lookAgain = () => document.visibilityState === "visible" && void look();
  const bannerWaits = () => !sameHero(form().hero, storedHero);
  const holdBack = (e: BeforeUnloadEvent) =>
    (saver.dirty() || bannerWaits() || besideUnsaved()) && e.preventDefault();
  window.addEventListener("visibilitychange", lookAgain);
  window.addEventListener("beforeunload", holdBack);
  onCleanup(() => {
    open = false;
    window.removeEventListener("visibilitychange", lookAgain);
    window.removeEventListener("beforeunload", holdBack);
    void saver
      .afterSaving(async () => !bannerWaits())
      .then((saved) => {
        if (!saved)
          showToast({ tone: "error", title: doc.texts().lost, closeLabel: t("common.close") });
      });
  });

  const change = (patch: Partial<PageForm>) => {
    setForm({ ...form(), ...patch });
    saver.change(form());
  };
  const update = (id: string, patch: Partial<SectionForm>) =>
    change({ sections: form().sections.map((s) => (s.id === id ? { ...s, ...patch } : s)) });

  const mainMarket = () => {
    const all = markets.data?.items ?? [];
    return all.find((m) => m.is_default) ?? all[0];
  };
  const [chosenLanguage, setLanguage] = createSignal<string>();
  const language = () => chosenLanguage() ?? mainMarket()?.default_locale ?? "";
  const [opened, setOpened] = createSignal<string>();
  const [said, setSaid] = createSignal("");
  const [removing, setRemoving] = createSignal<string>();
  const locales = createMemo(() => Object.keys(server().standard.title ?? {}), [], {
    equals: sameList,
  });
  const supported = (type: string) => server().supported_sections.includes(type);
  const components = () => (supported("component") ? server().components : []);
  const inTheme = (s: SectionForm) =>
    s.type === "component" ? !only() && Boolean(componentOf(server(), s)) : shows(s.type);
  const above = () => (form().hero ? 1 : 0);
  const mostOf = (type: SectionKind) => (type === "hero" ? 1 : MOST[type]);
  const used = (type: SectionKind) =>
    type === "hero" ? above() : form().sections.filter((s) => s.type === type).length;
  const full = () => form().sections.length + above() >= MAX_SECTIONS;
  const only = () => doc.onlyShows(server());
  const shows = (type: SectionKind) => (only() ? type === only() : supported(type));
  const ids = createMemo(() => form().sections.map((s) => s.id), [], { equals: sameList });
  const find = (id: string) => form().sections.find((s) => s.id === id);
  const locked = () => Boolean(server().hero_test);
  const heroUnsaved = () => locked() && !sameHero(form().hero, liveHero());
  const liveHero = () => {
    const { hero } = server();
    return hero && heroForm(hero);
  };
  const single = [...(form().hero ? ["hero"] : []), ...ids()];
  if (single.length === 1) setOpened(single[0]);
  else if (only()) setOpened(only() === "hero" ? "hero" : form().sections.find(inTheme)?.id);

  const languages = () => [language(), ...locales()];
  const nameOf = (s: SectionForm) => sectionName(s, languages(), server().components);

  const focus = (selector: string | undefined) =>
    selector ? document.querySelector<HTMLElement>(selector) : undefined;
  let focusNext: string | undefined;
  const returnFocus = () => {
    const to = focus(focusNext);
    focusNext = undefined;
    return to;
  };
  const row = (id: string) => `[data-section="${id}"]`;
  const PUBLISH = "#home-save button[type=submit]";
  const DISCARD = "#home-save [data-discard]";
  const HISTORY = "#home-history summary";
  const ADD = "#home-add button";
  const CONTROL = ":is(input, textarea, select, [contenteditable]):not(:disabled)";

  const move = (id: string, by: -1 | 1) => {
    const from = form().sections.findIndex((s) => s.id === id);
    change({ sections: moveItem(form().sections, from, by) });
    const at = ids().indexOf(id);
    const name = find(id);
    if (name)
      setSaid(
        t("homePage.moved", {
          name: nameOf(name),
          position: at + 1 + above(),
          count: ids().length + above(),
        }),
      );
    const stuck = by < 0 ? at === 0 : at === ids().length - 1;
    focus(`${row(id)} [data-move="${stuck ? -by : by}"]`)?.focus();
  };
  const add = (section: SectionForm) => {
    if (replacing()) return;
    change({ sections: [...form().sections, section] });
    setOpened(section.id);
    setSaid(t("homePage.added", { name: nameOf(section), position: ids().length + above() }));
    focusNext = `${row(section.id)} button[aria-expanded]`;
  };
  const addHero = () => {
    if (replacing()) return;
    change({ hero: heroForm({}) });
    setOpened("hero");
    setSaid(t("homePage.added", { name: typeName("hero"), position: 1 }));
    focusNext = `${row("hero")} button[aria-expanded]`;
  };
  const remove = (id: string) => {
    const section = find(id);
    const at = ids().indexOf(id);
    if (!section && id !== "hero") return;
    setSaid(t("homePage.removed", { name: section ? nameOf(section) : typeName("hero") }));
    if (section) change({ sections: form().sections.filter((s) => s.id !== id) });
    else change({ hero: undefined });
    const next = ids()[Math.max(at, 0)] ?? ids()[at - 1] ?? (form().hero && "hero");
    focusNext = next ? `${row(next)} button[aria-expanded]` : ADD;
    setRemoving(undefined);
  };

  const place = createMemo(() => refusedPlace(refused()));
  const waitsForPicture = () => codeOf(refused()) === "invalid_home_image";
  const refusedPicture = () => {
    const { section = "", field = "" } = place() ?? {};
    if (section === "hero") return form().hero?.image;
    const s = find(section);
    const block = blockAt(s, place());
    if (block) return "asset_id" in block.block ? block.block.asset_id : undefined;
    return s?.type === "component" ? pictureOf(valueAt(s.settings, field))?.asset_id : s?.image;
  };
  const assets = createQuery(() => ({
    ...assetsQuery(),
    enabled: waitsForPicture(),
    refetchInterval: 2000,
  }));
  const pictureStatus = createMemo(() =>
    waitsForPicture()
      ? assets.data?.items.find((a) => a.id === refusedPicture())?.status
      : undefined,
  );
  createEffect(
    on(
      () => doc.changedAt?.(),
      () => void look(),
      { defer: true },
    ),
  );
  createEffect(
    on(
      () => doc.accepted?.(),
      () => void look(true),
      { defer: true },
    ),
  );
  createEffect(
    on(
      () => doc.takenDown?.(),
      (now) => {
        if (!now) return;
        setServer({ ...server(), current: { ...server().current, ...inShop(now) } });
        takeOver(now);
      },
      { defer: true },
    ),
  );
  createEffect(
    on(pictureStatus, (status) => {
      if (status === "ready") saver.goOn();
    }),
  );
  const pictureOnItsWay = () => {
    const status = pictureStatus();
    return status === "pending" || status === "processing";
  };

  const problem = () => {
    const { section, field, locale } = place() ?? {};
    const error = refused();
    const s = find(section ?? "");
    if (pictureOnItsWay()) return t("homePage.pictureComing");
    const component = componentOf(server(), s);
    if (component) {
      const why =
        s &&
        codeOf(error) !== "unknown_reference" &&
        placeProblem(component, s.settings, field ?? "", locale);
      return why ? t(why.key, why.limits) : refusal(error);
    }
    const block = blockAt(s, place());
    if (block) return `${t("sectionEditor.block", { n: block.at + 1 })} ${refusal(error)}`;
    if (field && field in TEXT_LIMITS) {
      const texts = { ...form().hero, ...s }[field as "alt"];
      const { key, max } = textProblem(field, texts?.[locale ?? ""] ?? "");
      return t(key, { max });
    }
    if (field === "href") return t("errors.invalid_href");
    if (field === "product_ids" && codeOf(error) === "invalid_home")
      return t("homePage.pickProducts", { max: MAX_PRODUCTS });
    if (field === "category_ids" && codeOf(error) === "invalid_home")
      return t("homePage.tooManyCategories", {
        max: MAX_CATEGORIES[s?.layout === "small" ? "small" : "large"],
      });
    if (s?.type === "for_you" && !field) return t("homePage.forYouHint");
    return refusal(error);
  };
  const problemIn = (section: string) => (field: string, locale?: string) => {
    const at = place();
    if (at?.section !== section || at.field !== field) return undefined;
    return locale && at.locale && at.locale !== locale ? undefined : problem();
  };
  const blockAt = (s: SectionForm | undefined, where: Place | undefined) => {
    const [part, sent] = where?.field?.split(".") ?? [];
    if (s?.type !== "page_text" || part !== "blocks" || !sent) return undefined;
    const blocks = s.blocks[where?.locale ?? ""] ?? [];
    const at = blockSentAs(blocks, Number(sent));
    const block = blocks[at];
    return block && { at, block };
  };
  const [reveal, setReveal] = createSignal<string | undefined>(undefined, { equals: false });
  const goTo = ({ section, field, locale }: Place) => {
    setOpened(section);
    setReveal(field);
    if (locale) speak(locale);
    const block = blockAt(find(section), { section, field, locale });
    const at = block ? `[data-block="${block.at}"]` : `[data-field="${field}"]`;
    const inside = field && focus(`${row(section)} ${at} ${CONTROL}`);
    (inside || focus(`${row(section)} button[aria-expanded]`))?.focus();
  };
  const missing = createMemo(() =>
    server().missing_translations.flatMap(({ section, locale }) => {
      const s = find(section);
      if (s && !inTheme(s)) return [];
      const texts = section === "hero" ? form().hero : s;
      const component = componentOf(server(), s);
      const field =
        s && component
          ? untranslatedAt(component, s.settings, locale)
          : texts && untranslated(texts, locale);
      if (!field) return [];
      const title = headingOf(form().hero?.title ?? {}, languages());
      const name = s ? nameOf(s) : [typeName("hero"), title].filter(Boolean).join(": ");
      const label = `${name}: ${languageName(locale)}`;
      return [{ key: `${section}.${locale}`, section, field, locale, label }];
    }),
  );
  const missingKeys = createMemo(() => missing().map((m) => m.key), [], { equals: sameList });
  const placeName = () => {
    const { section, locale } = place() ?? {};
    const s = find(section ?? "");
    const name = s ? nameOf(s) : typeName("hero");
    return locale ? `${name} (${languageName(locale)})` : name;
  };

  const publish = createMutation(() => ({
    mutationFn: async (when: PublishWhen | undefined) => {
      if (heroUnsaved()) saver.change(form());
      const done = await saver.afterSaving(async () => {
        const { said, now } = await doc.publish(revision(), when);
        setServer({ ...server(), current: now });
        wrote(now);
        takeOver(now);
        return said;
      });
      if (!done) return;
      doc.liveChanged();
      setUnpublished(false);
      if (open) showToast({ title: done, closeLabel: t("common.close") });
      void look();
      await versions.refetch();
    },
    onError: (error, when) => {
      if (codeOf(error) === "home_live_changed") void askAgain(when).catch(failed);
      else failed(error);
    },
  }));
  const askAgain = async (when: PublishWhen | undefined) => {
    const now = await doc.read();
    if (overtakes(now.current, revision())) return setTheirs(now);
    setServer(now);
    ask(when);
  };
  const ask = (when: PublishWhen | undefined) => {
    focusNext = PUBLISH;
    setQuestion({ when, about: whatChanged(), now: server().current });
  };
  const askToPublish = (when?: PublishWhen) => {
    if (busy() || server().home_test) return;
    if (news().length > 0 && !theirs()) ask(when);
    else publish.mutate(when);
  };
  const discard = createMutation(() => ({
    mutationFn: async () => {
      await saver.discardingUnsaved(async () => {
        const { draft } = revision();
        if (draft) await doc.discard(draft);
        const now = await doc.read();
        wrote(now.revision);
        loadContent(now);
      });
      if (open) showToast({ title: t("homePage.discarded"), closeLabel: t("common.close") });
    },
    onError: failed,
  }));
  const restore = createMutation(() => ({
    mutationFn: async (v: Version) => {
      const done = await saver.afterSaving(async () => {
        await doc.restore(v.id);
        const now = await doc.read();
        void qc.invalidateQueries({ queryKey: listKey });
        if (!now.draft) loadContent(now);
        else if (overtakes(now.current, revision())) setTheirs(now);
        else setServer(now);
        return true;
      });
      if (!done) return;
      doc.liveChanged();
      if (open) showToast({ title: t("homePage.restored"), closeLabel: t("common.close") });
      await versions.refetch();
    },
    onError: failed,
  }));
  const test = createMutation(() => ({
    mutationFn: async () => {
      if (heroUnsaved()) saver.change(form());
      const made = await saver.afterSaving(async () => doc.test?.(revision().draft ?? ""));
      if (!made || !open) return;
      navigate(`/experiments/${made}`);
      showToast({ title: t("experiments.form.created"), closeLabel: t("common.close") });
    },
    onError: failed,
  }));
  const loading = createMutation(() => ({
    mutationFn: async (home: Loaded | undefined) => {
      if (home) await saver.discardingUnsaved(async () => load(home));
      else await saver.afterSaving(async () => load(await doc.read()));
    },
    onError: failed,
  }));
  const [asking, setAsking] = createSignal(false);
  const [question, setQuestion] = createSignal<{
    when?: PublishWhen;
    about: string;
    now: Revision;
  }>();
  const [lookingBack, setLookingBack] = createSignal(false);
  const replacing = () => discard.isPending || restore.isPending || loading.isPending;
  const busy = () => replacing() || publish.isPending || test.isPending;
  const blocked = () => busy() || Boolean(theirs() || server().home_test);
  const ready = () => (changed() || doc.notInShop?.() === true) && !blocked();
  const mine = () => state().at !== "saved";
  const changed = () => unpublished() || mine();

  const winnerIsLive = (home: Loaded) => (home.winner_since ?? null) !== (winnerSince ?? null);
  const discarded = (home: Loaded) =>
    !home.draft && (home.current.live ?? null) === (server().current.live ?? null);
  const loadSaved = (home?: Loaded) => {
    loading.mutate(home);
    jumpTo("home-sections");
  };
  const keepMine = (home: Loaded) => {
    if (winnerIsLive(home)) setForm({ ...form(), hero: pageForm(home.draft ?? home).hero });
    const { live } = winnerIsLive(home) ? home.revision : revision();
    winnerSince = home.winner_since;
    setServer(home);
    setRevision({ ...revision(), live, draft: home.current.draft });
    setTheirs(undefined);
    saver.change(form());
    saver.goOn();
    jumpTo("home-sections");
  };

  const [view, setView] = createSignal<{ market?: string; locale?: string }>({});
  const market = () => {
    const chosen = markets.data?.items.find((m) => m.id === view().market);
    return chosen ?? mainMarket();
  };
  const locale = () => {
    const wanted = view().locale;
    const m = market();
    return wanted && m?.locales.includes(wanted) ? wanted : m?.default_locale;
  };
  const speak = (l: string) => {
    setLanguage(l);
    const all = markets.data?.items ?? [];
    const speaks = market()?.locales.includes(l)
      ? market()
      : all.find((m) => m.locales.includes(l));
    if (speaks) setView({ market: speaks.id, locale: l });
  };
  const preview = createQuery(() => {
    const at = [revision().draft ?? revision().live ?? "live", doc.changedAt?.()].join("");
    const [in_, l] = [market()?.id, locale()];
    return {
      queryKey: [...previewKey, at, in_, l],
      enabled: Boolean(in_ && l),
      queryFn: async () => {
        const url = await doc.preview({ locale: l ?? "", market: in_ });
        return {
          url: `${url}&at=${encodeURIComponent(at)}#${untrack(opened) ?? ""}`,
          market: in_,
        };
      },
      staleTime: LINK_FRESH_MS,
      placeholderData: (before: Picture | undefined) => before,
    };
  });
  const pictureMarket = () => markets.data?.items.find((m) => m.id === preview.data?.market);

  const [editing, setEditing] = createSignal(true);
  const [pointed, setPointed] = createSignal<Pointed>();
  const [pointedSection, setPointedSection] = createSignal<string>();
  const typeAt = (id: string) => {
    if (id === "hero") return id;
    const s = find(id);
    return s && inTheme(s) ? s.type : undefined;
  };
  const [beside, setBeside] = createSignal<BesidePlace>();
  const [besideUnsaved, setBesideUnsaved] = createSignal(false);
  const [pageTitle, setPageTitle] = createSignal<PageTitle>();
  const [reload, setReload] = createSignal<Partial<Moved>>();
  const [leaving, setLeaving] = createSignal<() => void>();
  let leavingFor: (() => void) | undefined;
  const asked = (go: () => void) => {
    if (besideUnsaved()) setLeaving(() => go);
    else go();
  };
  useBeforeLeave((e) => {
    if (!besideUnsaved()) return;
    e.preventDefault();
    asked(() => e.retry(true));
  });
  const showBeside = (place: BesidePlace | undefined) => {
    if (pageTitle()?.changed) setReload({});
    setBesideUnsaved(false);
    setPageTitle(undefined);
    setBeside(place);
  };
  const openBeside = (place: BesidePlace) => {
    const now = beside();
    if (now && sameEditor(now, place)) return setBeside(place);
    asked(() => {
      showBeside(place);
      focus("#home-beside-title")?.focus();
    });
  };
  const backToSections = () =>
    asked(() => {
      showBeside(undefined);
      jumpTo("home-sections");
    });

  const point = (sent: PreviewPlace, named: string) => {
    if (replacing() || leaving()) return;
    const place = doc.placeHere(sent, named || pictureMarket()?.default_locale || "");
    if (!place) return setPointed(undefined);
    const notice = (about: Pointed) => {
      setPointed(about);
      focus("#home-pointed :is(a, button)")?.focus();
    };
    const shown = pictureMarket();
    const spoken = named || shown?.default_locale || "";
    const languages = shown?.locales.includes(spoken) && {
      locale: spoken,
      marketLocale: shown.default_locale,
    };
    if (place.kind === "section") {
      const type = typeAt(place.id);
      if (!type || !languages) return notice({ kind: "theme", where: "home" });
      setPointed(undefined);
      asked(() => {
        showBeside(undefined);
        setView({ market: shown?.id, locale: spoken });
        setPointedSection(place.id);
        const field =
          place.block === undefined ? fieldAt(type, place.part) : `blocks.${place.block}`;
        goTo({ section: place.id, field, locale: spoken });
      });
    } else if (place.kind === "logo") {
      setPointed(undefined);
      openBeside(place);
    } else if (place.kind === "menu") {
      if (!languages) return notice({ kind: "theme", where: "other" });
      setPointed(undefined);
      openBeside({ ...place, ...languages });
    } else if ((place.kind === "page" || place.kind === "post") && place.slug) {
      if (!languages) return notice({ kind: "theme", where: "other" });
      setPointed(undefined);
      openBeside({ ...place, ...languages, slug: place.slug });
    } else notice(place);
  };
  const aiUsage = useAiUsage();
  const adviceOn = (place: Pointed): Advice => {
    const href = pageOf(place);
    if (place.kind !== "theme")
      return { link: { href, label: t(`homePage.pointedOpen.${place.kind}`) } };
    if (!can("admin")) return { why: t("homePage.askAdmin") };
    const usage = aiUsage.data;
    if (usage?.provider === "disabled")
      return { why: t("homePage.aiOff"), link: { href, label: t("homePage.openTheme") } };
    if (usage && usage.tokens_used >= usage.tokens_quota)
      return {
        why: t("ai.quotaExceeded"),
        link: { href: "/settings/ai", label: t("ai.seeUsage") },
      };
    const aiPrompt = `${t(`homePage.askAiAt.${place.where}`)} `;
    return { link: { href, label: t("homePage.askAi"), state: { aiPrompt } } };
  };
  const typed = createMemo(() => {
    const [now, saved] = [form(), pageForm(server().draft ?? server())];
    const place = beside();
    const title = place && "locale" in place && pageTitle();
    const sections = previewTexts(
      {
        hero: locked() ? saved.hero : now.hero,
        sections: now.sections.filter(inTheme),
      },
      saved,
      locale() ?? "",
      doc.path(locale() ?? ""),
    );
    return title ? [...sections, { ...title, locale: place.locale }] : sections;
  });

  const emptyIn = (id: string) => {
    const gaps = server().empty_sections.filter((e) => e.section === id);
    return [...new Set(gaps.map((e) => e.reason))].map((reason) => {
      const where = gaps.filter((e) => e.reason === reason).map((e) => e.market);
      const names = (markets.data?.items ?? []).filter((m) => where.includes(m.id));
      return `${names.map((m) => m.name).join(", ")}: ${t(`homePage.empty.${reason}`)}`;
    });
  };
  const onlyIn = (s: SectionForm) =>
    (markets.data?.items ?? [])
      .filter((m) => s.markets.includes(m.id))
      .map((m) => m.name)
      .join(", ");

  const versionName = ({ hero, number }: Version) => {
    if (!hero) return t("sectionEditor.version", { number });
    return Object.values(hero.title ?? {})[0] ?? t("homePage.standardLook");
  };
  const history = (items: Accessor<Version[]>) => {
    const versionIds = createMemo(() => items().map((v) => v.id), [], { equals: sameList });
    return (
      <ul class="divide-y divide-border">
        <For each={versionIds()}>
          {(id, i) => (
            <Show when={items().find((v) => v.id === id)}>
              {(v) => (
                <li class="flex flex-wrap items-center justify-between gap-3 py-3">
                  <div class="min-w-0 text-sm">
                    <p class="font-semibold text-heading wrap-anywhere">
                      {versionName(v())}{" "}
                      <Show when={i() === 0}>
                        <Badge tone="success">{t("homePage.live")}</Badge>
                      </Show>
                    </p>
                    <p class="figures text-muted-foreground wrap-anywhere">
                      {formatDateTime(v().published_at)}
                      <Show when={v().author_email}>{(email) => <> · {email()}</>}</Show>
                    </p>
                    <p class="text-muted-foreground wrap-anywhere">
                      {sectionsOf(v().sections, languages(), server().components) ||
                        (v().hero && t("homePage.onlyHero"))}
                    </p>
                  </div>
                  <Show when={i() > 0}>
                    <ActionButton
                      small
                      label={t("homePage.restoreFrom", { date: formatDateTime(v().published_at) })}
                      pending={restore.isPending && restore.variables?.id === id}
                      off={blocked()}
                      onClick={() => restore.mutate(v())}
                    >
                      {t("homePage.restore")}
                    </ActionButton>
                  </Show>
                </li>
              )}
            </Show>
          )}
        </For>
      </ul>
    );
  };

  const shared = {
    get locales() {
      return locales();
    },
    get language() {
      return language();
    },
    onLanguage: speak,
  };
  const status = () => {
    if (state().at === "waiting" || state().at === "saving") return t("homePage.saving");
    const error = refused();
    const why = place() ? `${placeName()}: ${problem()}` : error ? refusal(error) : undefined;
    if (why) return unsaved() ? t("homePage.notSaved", { why }) : t("homePage.notDone", { why });
    return unpublished() ? t("homePage.savedDraft") : doc.texts().nothingToPublish;
  };

  return (
    <>
      <Jumps
        label={t("themes.parts")}
        to={[
          ...(beside() ? [] : [{ headingId: "home-sections", label: t("homePage.sections") }]),
          { headingId: "home-preview", label: t("homePage.preview") },
        ]}
      />
      <p role="status" class="sr-only">
        {said()}
      </p>
      <div class="grid items-start gap-4 @4xl:grid-cols-2">
        <Show when={beside()}>
          {(place) => (
            <EditorBeside
              place={place()}
              onUnsaved={setBesideUnsaved}
              onSaved={(moved) => setReload({ ...moved })}
              onTitle={setPageTitle}
              onBack={backToSections}
            />
          )}
        </Show>
        <div hidden={Boolean(beside())} class="flex min-w-0 flex-col gap-4">
          {props.above}
          <form
            class="flex min-w-0 flex-col gap-4"
            onSubmit={(e) => {
              e.preventDefault();
              if (ready()) askToPublish();
            }}
          >
            <Show when={theirs()}>
              {(home) => (
                <Alert
                  tone="warning"
                  live
                  title={
                    winnerIsLive(home()) ? t("homePage.overtakenTitle") : doc.texts().theirsTitle
                  }
                  actions={
                    <>
                      <Button loading={loading.isPending} onClick={() => loadSaved(home())}>
                        {t("homePage.takeTheirs")}
                      </Button>
                      <Show when={mine()}>
                        <Button disabled={loading.isPending} onClick={() => keepMine(home())}>
                          {t("homePage.keepMine")}
                        </Button>
                      </Show>
                    </>
                  }
                >
                  <Show when={!discarded(home())} fallback={t("homePage.theirsDiscarded")}>
                    {t(winnerIsLive(home()) ? "homePage.overtaken" : "homePage.theirs")}{" "}
                    <Show when={home().changed_by}>
                      {(email) => t("homePage.changedBy", { email: email() })}
                    </Show>
                  </Show>
                </Alert>
              )}
            </Show>
            <Show when={news().length > 0 && !theirs()}>
              <Alert
                tone="warning"
                live
                title={t("homePage.oldDraftTitle")}
                actions={
                  <Show when={notDrawn().length > 0 && !mine()}>
                    <Button loading={loading.isPending} onClick={() => loadSaved()}>
                      {t("homePage.takeTheirs")}
                    </Button>
                  </Show>
                }
              >
                {whatChanged()}
              </Alert>
            </Show>
            <Show when={server().hero_test}>
              {(test) => (
                <Alert tone="warning" live title={t("homePage.lockedTitle")}>
                  {t("homePage.locked", { name: test().name })}{" "}
                  <Show when={heroUnsaved()}>{t("homePage.heroWaits")} </Show>
                  <Show when={can("admin")}>
                    <A href={`/experiments/${test().id}`} class={linkClass}>
                      {t("homePage.openTest")}
                    </A>
                  </Show>
                </Alert>
              )}
            </Show>
            <Show when={server().home_test}>
              {(running) => (
                <Alert tone="warning" live title={t("homePage.pageLockedTitle")}>
                  {t("homePage.pageLocked", { name: running().name })}{" "}
                  <Show when={can("admin")}>
                    <A href={`/experiments/${running().id}`} class={linkClass}>
                      {t("homePage.openTest")}
                    </A>
                  </Show>
                </Alert>
              )}
            </Show>
            <Card labelledBy="home-sections" title={t("homePage.sections")} padding="none">
              <ol id="home-list" class="divide-y divide-border" inert={replacing()}>
                <Show when={form().hero}>
                  {(hero) => (
                    <Row
                      id="hero"
                      title={typeName("hero")}
                      detail={headingOf(hero().title, languages())}
                      note={!shows("hero") && <span>{t("homePage.notInTheme")}</span>}
                      open={opened() === "hero"}
                      fromPreview={pointedSection() === "hero"}
                      onToggle={(now) => setOpened(now ? "hero" : undefined)}
                      actions={
                        doc.offers.includes("hero") && (
                          <RowMenu
                            name={typeName("hero")}
                            items={[
                              {
                                label: t("common.remove"),
                                danger: true,
                                onSelect: () => {
                                  focusNext = `${row("hero")} button[aria-haspopup]`;
                                  setRemoving("hero");
                                },
                              },
                            ]}
                          />
                        )
                      }
                    >
                      <HeroFields
                        {...shared}
                        hero={hero()}
                        standard={server().standard}
                        pictureHint={doc.offers.includes("hero") ? "none" : "product"}
                        locked={locked()}
                        problem={problemIn("hero")}
                        onChange={(patch) => change({ hero: { ...hero(), ...patch } })}
                      />
                    </Row>
                  )}
                </Show>
                <For each={ids()}>
                  {(id, i) => (
                    <Show when={find(id)}>
                      {(s) => (
                        <Row
                          id={id}
                          title={kindOf(s(), server().components)}
                          detail={detailOf(s(), languages(), server().components)}
                          note={
                            <>
                              <Show when={s().hidden}>
                                <Badge tone="neutral">{t("homePage.hidden")}</Badge>
                              </Show>
                              <Show when={s().markets.length > 0}>
                                <span>{t("homePage.onlyIn", { markets: onlyIn(s()) })}</span>
                              </Show>
                              <Show
                                when={inTheme(s())}
                                fallback={<span>{t("homePage.notInTheme")}</span>}
                              >
                                <For each={emptyIn(id)}>{(text) => <span>{text}</span>}</For>
                              </Show>
                            </>
                          }
                          open={opened() === id}
                          fromPreview={pointedSection() === id}
                          onToggle={(now) => setOpened(now ? id : undefined)}
                          actions={
                            <>
                              <Button
                                category="tertiary"
                                iconOnly
                                icon="chevron-up"
                                data-move="-1"
                                disabled={i() === 0}
                                aria-label={`${t("common.moveUp")}: ${nameOf(s())}`}
                                onClick={() => move(id, -1)}
                              />
                              <Button
                                category="tertiary"
                                iconOnly
                                icon="chevron-down"
                                data-move="1"
                                disabled={i() === ids().length - 1}
                                aria-label={`${t("common.moveDown")}: ${nameOf(s())}`}
                                onClick={() => move(id, 1)}
                              />
                              <RowMenu
                                name={nameOf(s())}
                                items={[
                                  {
                                    label: t(s().hidden ? "homePage.show" : "homePage.hide"),
                                    onSelect: () => {
                                      update(id, { hidden: !s().hidden });
                                      setSaid(
                                        t(s().hidden ? "homePage.nowHidden" : "homePage.nowShown", {
                                          name: nameOf(s()),
                                        }),
                                      );
                                    },
                                  },
                                  {
                                    label: t("common.remove"),
                                    danger: true,
                                    onSelect: () => {
                                      focusNext = `${row(id)} button[aria-haspopup]`;
                                      setRemoving(id);
                                    },
                                  },
                                ]}
                              />
                            </>
                          }
                        >
                          <SectionFields
                            {...shared}
                            section={s()}
                            component={componentOf(server(), s())}
                            askForTitle={doc.askForTitle}
                            reveal={opened() === id ? reveal() : undefined}
                            markets={markets.data?.items ?? []}
                            problem={problemIn(id)}
                            onChange={(patch) => update(id, patch)}
                          />
                        </Row>
                      )}
                    </Show>
                  )}
                </For>
              </ol>
              <Show
                when={!only()}
                fallback={
                  <div class="border-t border-border p-3">
                    <Alert tone="info" title={t("homePage.onlyHeroTitle")}>
                      {t(only() === "hero" ? "homePage.onlyHeroText" : "sectionEditor.onlyText")}{" "}
                      <A href="/themes" class={linkClass}>
                        {t("homePage.openTheme")}
                      </A>
                    </Alert>
                    <Show when={only() === "page_text" && !used("page_text")}>
                      <Button class="mt-3" onClick={() => add(blankSection("page_text"))}>
                        {t("sectionEditor.writeText")}
                      </Button>
                    </Show>
                  </div>
                }
              >
                <div id="home-add" class="border-t border-border p-3" inert={replacing()}>
                  <Menu
                    placement="bottom-start"
                    triggerClass={buttonClass({})}
                    trigger={
                      <>
                        <Icon name="plus" />
                        {t("homePage.add")}
                        <Icon name="chevron-down" />
                      </>
                    }
                    triggerLabel={t("homePage.add")}
                    returnFocus={returnFocus}
                    items={[
                      ...doc.offers.filter(supported).map((type) => ({
                        label: t("homePage.atMost", { name: typeName(type), max: mostOf(type) }),
                        disabled: full() || used(type) >= mostOf(type),
                        onSelect: () => (type === "hero" ? addHero() : add(blankSection(type))),
                      })),
                      ...components().map((component, i) => ({
                        label: componentName(component),
                        disabled: full(),
                        separatorBefore: i === 0,
                        onSelect: () => add(componentSection(component)),
                      })),
                    ]}
                  />
                  <p class="mt-2 text-sm text-muted-foreground">
                    {t("homePage.sectionsHint", { max: MAX_SECTIONS })}
                  </p>
                </div>
              </Show>
            </Card>
            <div id="home-save" class="contents">
              <SaveBar>
                <Show when={missing().length > 0}>
                  <Collapse
                    class="w-full"
                    summary={t("homePage.missing", { count: missing().length })}
                  >
                    <p class="text-sm">{t("homePage.missingHint")}</p>
                    <ul class="mt-1 flex max-h-40 flex-col items-start gap-1 overflow-y-auto p-1">
                      <For each={missingKeys()}>
                        {(key) => (
                          <Show when={missing().find((m) => m.key === key)}>
                            {(m) => (
                              <li>
                                <button
                                  type="button"
                                  class={`min-h-control-sm text-left text-sm wrap-anywhere ${linkClass}`}
                                  onClick={(e) => {
                                    e.currentTarget.closest("details")?.removeAttribute("open");
                                    goTo(m());
                                  }}
                                >
                                  {m().label}
                                </button>
                              </li>
                            )}
                          </Show>
                        )}
                      </For>
                    </ul>
                  </Collapse>
                </Show>
                <ActionButton
                  submit
                  pending={publish.isPending && !publish.variables}
                  off={!ready()}
                >
                  {doc.texts().publish}
                </ActionButton>
                {props.actions?.({
                  publish: askToPublish,
                  publishing: () => (publish.isPending ? publish.variables : undefined),
                  off: blocked,
                })}
                <Show when={doc.test && can("admin")}>
                  <ActionButton
                    pending={test.isPending}
                    off={!ready()}
                    onClick={() => test.mutate()}
                  >
                    {t("homePage.test")}
                  </ActionButton>
                </Show>
                <Show when={changed() && !doc.notInShop?.()}>
                  <Button
                    category="tertiary"
                    data-discard
                    disabled={busy()}
                    onClick={() => {
                      focusNext = DISCARD;
                      setAsking(true);
                    }}
                  >
                    {t("homePage.discard")}
                  </Button>
                </Show>
                <p
                  role="status"
                  data-testid="save-state"
                  class="min-w-0 text-sm text-muted-foreground"
                >
                  {status()}
                </p>
                <Show when={refused() && (place() || unsaved()) && !theirs() && !pictureOnItsWay()}>
                  <Button
                    size="small"
                    onClick={() => {
                      const to = place();
                      if (to) goTo(to);
                      else saver.goOn();
                    }}
                  >
                    {t(place() ? "homePage.goToField" : "common.retry")}
                  </Button>
                </Show>
              </SaveBar>
            </div>
          </form>
        </div>
        <Card
          labelledBy="home-preview"
          title={t("homePage.preview")}
          class="@4xl:sticky @4xl:top-4 @4xl:row-span-2"
        >
          <div class="mb-3 flex flex-wrap gap-3 empty:hidden">
            <Show when={(markets.data?.items.length ?? 0) > 1}>
              <SelectField
                label={t("homePage.previewMarket")}
                value={market()?.id ?? ""}
                options={(markets.data?.items ?? []).map((m) => ({ value: m.id, label: m.name }))}
                onChange={(id) => setView({ market: id })}
              />
            </Show>
            <Show when={(market()?.locales.length ?? 0) > 1}>
              <SelectField
                label={t("homePage.previewLanguage")}
                value={locale() ?? ""}
                options={(market()?.locales ?? []).map((l) => ({
                  value: l,
                  label: languageName(l),
                }))}
                onChange={(l) => setView({ market: market()?.id, locale: l })}
              />
            </Show>
          </div>
          <div class="mb-3">
            <SegmentedControl
              label={t("homePage.previewMode")}
              hideLabel
              value={editing() ? "edit" : "browse"}
              options={[
                { value: "edit", label: t("homePage.edit") },
                { value: "browse", label: t("homePage.browse") },
              ]}
              onChange={(mode) => {
                setEditing(mode === "edit");
                setPointed(undefined);
              }}
            />
          </div>
          <p data-testid="preview-state" class="mb-3 text-sm text-muted-foreground">
            {changed() ? t("homePage.previewDraft") : doc.texts().seen}{" "}
            {t(editing() ? "homePage.editHint" : "homePage.previewLinks")}
          </p>
          <Show when={pointed()}>
            {(place) => {
              const advice = createMemo(() => adviceOn(place()));
              return (
                <div id="home-pointed" data-testid="pointed" class="mb-3">
                  <Alert
                    tone="info"
                    live
                    dismissLabel={t("common.close")}
                    onDismiss={() => setPointed(undefined)}
                    actions={
                      advice().link && (
                        <A
                          href={advice().link?.href ?? ""}
                          state={advice().link?.state}
                          class={buttonClass({ size: "small" })}
                        >
                          {advice().link?.label}
                        </A>
                      )
                    }
                  >
                    {t(`homePage.pointed.${place().kind}`)} {advice().why}
                  </Alert>
                </div>
              );
            }}
          </Show>
          <Show when={preview.error}>{(e) => <Alert tone="info">{refusal(e())}</Alert>}</Show>
          <Show when={!preview.isError && preview.data}>
            {(picture) => (
              <PreviewFrame
                title={t("homePage.preview")}
                url={picture().url}
                editing={editing()}
                texts={typed()}
                marketLocale={pictureMarket()?.default_locale}
                reload={reload()}
                onPlace={point}
              />
            )}
          </Show>
        </Card>
        <section
          id="home-history"
          aria-label={t("homePage.history")}
          class="min-w-0 rounded-lg border border-border px-4 py-2"
        >
          <Collapse summary={t("homePage.history")} open={lookingBack()} onToggle={setLookingBack}>
            <QueryState query={versions}>{() => null}</QueryState>
            <Show when={versions.data}>
              {(items) => (
                <Show
                  when={items().length}
                  fallback={<p class="text-sm">{t("homePage.noHistory")}</p>}
                >
                  {history(items)}
                </Show>
              )}
            </Show>
          </Collapse>
        </section>
      </div>
      <ConfirmDialog
        open={leaving() !== undefined}
        onOpenChange={(now) => !now && setLeaving(undefined)}
        title={t("homePage.leaveTitle")}
        description={t("homePage.leaveText")}
        confirmLabel={t("content.discardChanges")}
        cancelLabel={t("homePage.keepEditing")}
        danger
        returnFocus={() => {
          const go = leavingFor;
          leavingFor = undefined;
          if (go) {
            setTimeout(go);
            return undefined;
          }
          return focus(beside() ? "#home-beside-title" : "#home-sections");
        }}
        onConfirm={() => {
          leavingFor = leaving();
          setLeaving(undefined);
        }}
      />
      <ConfirmDialog
        open={removing() !== undefined}
        onOpenChange={(now) => !now && setRemoving(undefined)}
        title={t("homePage.removeTitle")}
        description={t("homePage.removeText")}
        confirmLabel={t("common.remove")}
        cancelLabel={t("common.cancel")}
        danger
        returnFocus={returnFocus}
        onConfirm={() => remove(removing() ?? "")}
      />
      <ConfirmDialog
        open={question() !== undefined}
        onOpenChange={(now) => {
          if (now) return;
          setQuestion(undefined);
          focusNext = HISTORY;
          setLookingBack(true);
        }}
        title={t("homePage.oldDraftTitle")}
        description={question()?.about ?? ""}
        confirmLabel={t("homePage.publishAnyway")}
        cancelLabel={t("homePage.lookFirst")}
        returnFocus={returnFocus}
        onConfirm={() => {
          const asked = question();
          setQuestion(undefined);
          if (!asked) return;
          setRevision({ ...asked.now, draft: revision().draft });
          setDrawn(inShop(asked.now));
          publish.mutate(asked.when);
        }}
      />
      <ConfirmDialog
        open={asking()}
        onOpenChange={setAsking}
        returnFocus={returnFocus}
        title={t("homePage.discardTitle")}
        description={t("homePage.discardText")}
        confirmLabel={t("homePage.discard")}
        cancelLabel={t("common.cancel")}
        danger
        onConfirm={() => {
          focusNext = PUBLISH;
          setAsking(false);
          discard.mutate();
        }}
      />
    </>
  );
}

function Row(props: {
  id: string;
  title: string;
  detail: string;
  note?: JSX.Element;
  actions?: JSX.Element;
  open: boolean;
  fromPreview: boolean;
  onToggle: (open: boolean) => void;
  children: JSX.Element;
}) {
  const seen = createMemo<boolean>((before) => before || props.open, false);
  return (
    <li data-section={props.id} class="min-w-0">
      <div class="flex items-center gap-1 px-2 py-1.5">
        <h3 class="min-w-0 flex-1 text-sm">
          <button
            type="button"
            aria-expanded={props.open}
            class="flex min-h-control w-full min-w-0 items-center gap-2 rounded-md px-2 text-left hover:bg-muted"
            onClick={() => props.onToggle(!props.open)}
          >
            <Icon name={props.open ? "chevron-down" : "chevron-right"} />
            <span class="min-w-0 wrap-anywhere">
              <span class="font-semibold text-heading">{props.title}</span>{" "}
              <span class="font-normal text-muted-foreground">{props.detail}</span>
            </span>
          </button>
        </h3>
        {props.actions}
      </div>
      <div class="flex flex-wrap items-center gap-x-3 gap-y-1 px-10 pb-2 text-sm text-muted-foreground empty:hidden">
        {props.note}
      </div>
      <Show when={seen()}>
        <div class="border-t border-border bg-background p-4" hidden={!props.open}>
          <Show when={props.fromPreview}>
            <Button size="small" class="mb-4 @4xl:hidden" onClick={() => jumpTo("home-preview")}>
              {t("homePage.backToPreview")}
            </Button>
          </Show>
          {props.children}
        </div>
      </Show>
    </li>
  );
}
