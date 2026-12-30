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
import { ActionButton } from "../components/ActionButton.tsx";
import { assetsQuery } from "../components/ContentAsset.tsx";
import { type BesidePlace, EditorBeside, sameEditor } from "../components/home/EditorBeside.tsx";
import {
  componentName,
  detailOf,
  headingOf,
  kindOf,
  nameOf as sectionName,
  sectionsOf,
  typeName,
} from "../components/home/names.ts";
import { HeroFields, SectionFields } from "../components/home/SectionFields.tsx";
import { Jumps, jumpTo } from "../components/Jumps.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { RowMenu } from "../components/Row.tsx";
import { SaveBar } from "../components/SaveBar.tsx";
import { PreviewFrame } from "../components/theme/Preview.tsx";
import { formatDateTime, languageName, t } from "../i18n/index.ts";
import { useAiUsage } from "../lib/ai.ts";
import {
  ApiError,
  api,
  type Schemas,
  submission,
  tenantHeader,
  tenantId,
  unwrap,
} from "../lib/api.ts";
import { autosave, type SaveState } from "../lib/autosave.ts";
import type { Moved } from "../lib/beside.ts";
import { pictureOf, placeProblem, untranslatedAt, valueAt } from "../lib/component-form.ts";
import { refusal } from "../lib/content-api.ts";
import { moveItem } from "../lib/content-form.ts";
import {
  blankSection,
  componentOf,
  componentSection,
  type Home,
  heroForm,
  heroInput,
  MAX_CATEGORIES,
  MAX_PRODUCTS,
  MAX_SECTIONS,
  MOST,
  type PageForm,
  type Place,
  pageForm,
  refusedPlace,
  SECTION_TYPES,
  type SectionForm,
  sameHero,
  sameRevision,
  sectionInput,
  TEXT_LIMITS,
  textProblem,
  untranslated,
} from "../lib/home-page.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import {
  type Elsewhere,
  fieldAt,
  type PageTitle,
  type PreviewPlace,
  previewTexts,
} from "../lib/preview-place.ts";
import { useMarkets } from "../lib/queries.ts";

type Version = Schemas["HomeVersion"];
interface Picture {
  url: string;
  market: string | undefined;
}

const PAGES = {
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
const read = (header: ReturnType<typeof tenantHeader>) =>
  unwrap(api.GET("/admin/v1/home", { params: { header } }));

export default function HomePage() {
  return (
    <>
      <PageHeader title={t("homePage.pageTitle")} description={t("homePage.intro")} />
      <Show when={tenantId()} keyed>
        {(_shop) => <ShopHomePage />}
      </Show>
    </>
  );
}

function ShopHomePage() {
  const header = tenantHeader();
  const home = createQuery(() => ({
    queryKey: tenantKey("home"),
    queryFn: () => read(header),
    staleTime: Number.POSITIVE_INFINITY,
    gcTime: 0,
  }));
  return (
    <Show when={home.data} fallback={<QueryState query={home}>{() => null}</QueryState>}>
      {(data) => <Editor start={untrack(data)} />}
    </Show>
  );
}

function Editor(props: { start: Home }) {
  const start = untrack(() => props.start);
  const header = tenantHeader();
  const previewKey = tenantKey("home-preview");
  const versionsKey = tenantKey("home-versions");
  const testsKey = tenantKey("experiments");
  const comparedKeys = [tenantKey("experiment"), tenantKey("home-live")];
  const qc = useQueryClient();
  const navigate = useNavigate();
  const { can } = useMembership();
  const markets = useMarkets();
  const versions = createQuery(() => ({
    queryKey: versionsKey,
    queryFn: () => unwrap(api.GET("/admin/v1/home/versions", { params: { header } })),
  }));

  const [server, setServer] = createSignal(start);
  const [form, setForm] = createSignal(pageForm(start));
  const [revision, setRevision] = createSignal(start.revision);
  const [oldDraft, setOldDraft] = createSignal(start.draft?.live_changed === true);
  const [unpublished, setUnpublished] = createSignal(Boolean(start.draft));
  const [state, setState] = createSignal<SaveState>({ at: "saved" });
  const [refused, setRefused] = createSignal<unknown>();
  const [unsaved, setUnsaved] = createSignal(false);
  const [theirs, setTheirs] = createSignal<Home>();
  let winnerSince = start.winner_since;
  let storedHero = pageForm(start).hero;
  let open = true;

  const load = (home: Home) => {
    setServer(home);
    setForm(pageForm(home));
    setRevision(home.revision);
    setOldDraft(home.draft?.live_changed === true);
    setUnpublished(Boolean(home.draft));
    setTheirs(undefined);
    winnerSince = home.winner_since;
    storedHero = pageForm(home).hero;
  };
  const put = async (page: PageForm) => {
    const { hero_test, hero } = server();
    const { id } = await unwrap(
      api.PUT("/admin/v1/home/draft", {
        params: { header },
        body: {
          hero: hero_test ? hero : heroInput(page.hero),
          sections: page.sections.map(sectionInput),
          winner_since: winnerSince,
          revision: revision(),
        },
      }),
    );
    setRevision({ ...revision(), draft: id });
    storedHero = hero_test ? heroForm(hero) : page.hero;
    setUnpublished(true);
  };
  const save = async (page: PageForm) => {
    try {
      await put(page);
    } catch (e) {
      if (codeOf(e) !== "hero_test_running") throw e;
      setServer(await read(header));
      if (!server().hero_test) throw e;
      await put(page);
    }
    void look();
  };
  const look = async () => {
    const asked = revision();
    const now = await read(header).catch(() => undefined);
    if (!now || saver.dirty() || !sameRevision(revision(), asked)) return;
    const waited = heroUnsaved();
    setServer(now);
    if (!sameRevision(now.revision, asked)) setTheirs(now);
    else if (waited && !now.hero_test) saver.change(form());
  };
  const failed = (error: unknown) => {
    setUnsaved(false);
    setRefused(() => error);
    setState({ at: "refused", error });
    if (overtaken(error)) void read(header).then(setTheirs, () => {});
    if (["hero_test_running", "home_test_running"].includes(codeOf(error) ?? ""))
      void read(header).then(setServer, () => {});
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
          showToast({ tone: "error", title: t("homePage.lost"), closeLabel: t("common.close") });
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
    s.type === "component" ? Boolean(componentOf(server(), s)) : supported(s.type);
  const full = () => form().sections.length + 1 >= MAX_SECTIONS;
  const onlyHero = () => !SECTION_TYPES.some(supported);
  const ids = createMemo(() => form().sections.map((s) => s.id), [], { equals: sameList });
  const find = (id: string) => form().sections.find((s) => s.id === id);
  const locked = () => Boolean(server().hero_test);
  const heroUnsaved = () => locked() && !sameHero(form().hero, heroForm(server().hero));
  if (ids().length === 0 || onlyHero()) setOpened("hero");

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
  const CONTROL = ":is(input, textarea, select):not(:disabled)";

  const move = (id: string, by: -1 | 1) => {
    const from = form().sections.findIndex((s) => s.id === id);
    change({ sections: moveItem(form().sections, from, by) });
    const at = ids().indexOf(id);
    const name = find(id);
    if (name)
      setSaid(
        t("homePage.moved", { name: nameOf(name), position: at + 2, count: ids().length + 1 }),
      );
    const stuck = by < 0 ? at === 0 : at === ids().length - 1;
    focus(`${row(id)} [data-move="${stuck ? -by : by}"]`)?.focus();
  };
  const add = (section: SectionForm) => {
    if (replacing()) return;
    change({ sections: [...form().sections, section] });
    setOpened(section.id);
    setSaid(t("homePage.added", { name: nameOf(section), position: ids().length + 1 }));
    focusNext = `${row(section.id)} button[aria-expanded]`;
  };
  const remove = (id: string) => {
    const section = find(id);
    const at = ids().indexOf(id);
    if (!section) return;
    setSaid(t("homePage.removed", { name: nameOf(section) }));
    change({ sections: form().sections.filter((s) => s.id !== id) });
    focusNext = `${row(ids()[at] ?? ids()[at - 1] ?? "hero")} button[aria-expanded]`;
    setRemoving(undefined);
  };

  const place = createMemo(() => refusedPlace(refused()));
  const waitsForPicture = () => codeOf(refused()) === "invalid_home_image";
  const refusedPicture = () => {
    const { section = "", field = "" } = place() ?? {};
    if (section === "hero") return form().hero.image;
    const s = find(section);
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
  const [reveal, setReveal] = createSignal<string | undefined>(undefined, { equals: false });
  const goTo = ({ section, field, locale }: Place) => {
    setOpened(section);
    setReveal(field);
    if (locale) speak(locale);
    const inside = field && focus(`${row(section)} [data-field="${field}"] ${CONTROL}`);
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
      const title = headingOf(form().hero.title, languages());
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
    mutationFn: async () => {
      if (heroUnsaved()) saver.change(form());
      const live = await saver.afterSaving(async () => {
        const { draft } = revision();
        if (draft)
          await unwrap(api.POST("/admin/v1/home/publish", { params: { header }, body: { draft } }));
        setRevision({ live: draft, draft: null });
        return true;
      });
      if (!live) return;
      liveChanged();
      setOldDraft(false);
      setUnpublished(false);
      if (open) showToast({ title: t("homePage.published"), closeLabel: t("common.close") });
      void look();
      await versions.refetch();
    },
    onError: failed,
  }));
  const discard = createMutation(() => ({
    mutationFn: async () => {
      await saver.discardingUnsaved(async () => {
        const now = await read(header);
        if (!sameRevision(now.revision, revision())) throw new ApiError(409, "home_draft_changed");
        await unwrap(api.DELETE("/admin/v1/home/draft", { params: { header } }));
        load(await read(header));
      });
      if (open) showToast({ title: t("homePage.discarded"), closeLabel: t("common.close") });
    },
    onError: failed,
  }));
  const restore = createMutation(() => ({
    mutationFn: async (v: Version) => {
      const done = await saver.afterSaving(async () => {
        await unwrap(
          api.POST("/admin/v1/home/versions/{id}/restore", {
            params: { header, path: { id: v.id } },
          }),
        );
        const now = await read(header);
        if (!now.draft) load(now);
        else if (now.draft.id === revision().draft) {
          setServer(now);
          setRevision(now.revision);
          setOldDraft(true);
        } else setTheirs(now);
        return true;
      });
      if (!done) return;
      liveChanged();
      if (open) showToast({ title: t("homePage.restored"), closeLabel: t("common.close") });
      await versions.refetch();
    },
    onError: failed,
  }));
  const liveChanged = () => {
    for (const queryKey of comparedKeys) void qc.invalidateQueries({ queryKey });
  };
  const creation = submission();
  const test = createMutation(() => ({
    mutationFn: async () => {
      if (heroUnsaved()) saver.change(form());
      const made = await saver.afterSaving(async () => {
        const body: Schemas["NewExperiment"] = {
          name: "home",
          change: { kind: "home", draft: revision().draft ?? "" },
        };
        return unwrap(
          api.POST("/admin/v1/experiments", {
            params: { header: { ...creation.header(body), ...header } },
            body,
          }),
        );
      });
      if (!made) return;
      creation.done();
      await qc.invalidateQueries({ queryKey: testsKey });
      if (!open) return;
      navigate(`/experiments/${made.id}`);
      showToast({ title: t("experiments.form.created"), closeLabel: t("common.close") });
    },
    onError: failed,
  }));
  const [asking, setAsking] = createSignal(false);
  const [askingOld, setAskingOld] = createSignal(false);
  const [lookingBack, setLookingBack] = createSignal(false);
  const replacing = () => discard.isPending || restore.isPending;
  const busy = () => publish.isPending || discard.isPending || restore.isPending || test.isPending;
  const ready = () => changed() && !busy() && !theirs() && !server().home_test;
  const mine = () => state().at !== "saved";
  const changed = () => unpublished() || mine();

  const winnerIsLive = (home: Home) => (home.winner_since ?? null) !== (winnerSince ?? null);
  const discarded = (home: Home) =>
    !home.draft && sameRevision({ ...home.revision, draft: revision().draft }, revision());
  const takeTheirs = (home: Home) => {
    void saver.discardingUnsaved(async () => load(home));
    jumpTo("home-sections");
  };
  const keepMine = (home: Home) => {
    if (winnerIsLive(home)) setForm({ ...form(), hero: pageForm(home).hero });
    winnerSince = home.winner_since;
    setServer(home);
    setRevision(home.revision);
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
    const [at, in_, l] = [revision().draft ?? revision().live, market()?.id, locale()];
    return {
      queryKey: [...previewKey, at, in_, l],
      enabled: Boolean(in_ && l),
      queryFn: async () => {
        const { url } = await unwrap(
          api.POST("/admin/v1/home/preview", {
            params: { header },
            body: { locale: l ?? "", market: in_ },
          }),
        );
        return {
          url: `${url}&at=${at ?? "live"}#${untrack(opened) ?? ""}`,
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

  const point = (place: PreviewPlace, named: string) => {
    if (replacing() || leaving()) return;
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
        goTo({ section: place.id, field: fieldAt(type, place.part), locale: spoken });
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
    const [now, saved] = [form(), pageForm(server())];
    const place = beside();
    const title = place && "locale" in place && pageTitle();
    const sections = previewTexts(
      {
        hero: locked() ? saved.hero : now.hero,
        sections: now.sections.filter(inTheme),
      },
      saved,
      locale() ?? "",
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
                      {Object.values(v().hero.title ?? {})[0] ?? t("homePage.standardLook")}{" "}
                      <Show when={i() === 0}>
                        <Badge tone="success">{t("homePage.live")}</Badge>
                      </Show>
                    </p>
                    <p class="figures text-muted-foreground wrap-anywhere">
                      {formatDateTime(v().published_at)}
                      <Show when={v().author_email}>{(email) => <> · {email()}</>}</Show>
                    </p>
                    <p class="text-muted-foreground wrap-anywhere">
                      {sectionsOf(v(), languages(), server().components)}
                    </p>
                  </div>
                  <Show when={i() > 0}>
                    <ActionButton
                      small
                      label={t("homePage.restoreFrom", { date: formatDateTime(v().published_at) })}
                      pending={restore.isPending && restore.variables?.id === id}
                      off={busy() || Boolean(theirs()) || Boolean(server().home_test)}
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
    return t(unpublished() ? "homePage.savedDraft" : "homePage.allLive");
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
        <form
          hidden={Boolean(beside())}
          class="flex min-w-0 flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            if (!ready()) return;
            if (oldDraft()) {
              focusNext = PUBLISH;
              setAskingOld(true);
            } else publish.mutate();
          }}
        >
          <Show when={theirs()}>
            {(home) => (
              <Alert
                tone="warning"
                live
                title={t(winnerIsLive(home()) ? "homePage.overtakenTitle" : "homePage.theirsTitle")}
                actions={
                  <>
                    <Button onClick={() => takeTheirs(home())}>{t("homePage.takeTheirs")}</Button>
                    <Show when={mine()}>
                      <Button onClick={() => keepMine(home())}>{t("homePage.keepMine")}</Button>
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
          <Show when={oldDraft() && !theirs()}>
            <Alert tone="warning" title={t("homePage.oldDraftTitle")}>
              {t("homePage.oldDraft")}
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
              <Row
                id="hero"
                title={typeName("hero")}
                detail={headingOf(form().hero.title, languages())}
                open={opened() === "hero"}
                fromPreview={pointedSection() === "hero"}
                onToggle={(now) => setOpened(now ? "hero" : undefined)}
              >
                <HeroFields
                  {...shared}
                  hero={form().hero}
                  standard={server().standard}
                  locked={locked()}
                  problem={problemIn("hero")}
                  onChange={(patch) => change({ hero: { ...form().hero, ...patch } })}
                />
              </Row>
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
              when={!onlyHero()}
              fallback={
                <div class="border-t border-border p-3">
                  <Alert tone="info" title={t("homePage.onlyHeroTitle")}>
                    {t("homePage.onlyHeroText")}{" "}
                    <A href="/themes" class={linkClass}>
                      {t("homePage.openTheme")}
                    </A>
                  </Alert>
                </div>
              }
            >
              <div class="border-t border-border p-3" inert={replacing()}>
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
                    ...SECTION_TYPES.filter(supported).map((type) => ({
                      label: t("homePage.atMost", { name: typeName(type), max: MOST[type] }),
                      disabled:
                        full() ||
                        form().sections.filter((s) => s.type === type).length >= MOST[type],
                      onSelect: () => add(blankSection(type)),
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
              <ActionButton submit pending={publish.isPending} off={!ready()}>
                {t("homePage.publish")}
              </ActionButton>
              <Show when={can("admin")}>
                <ActionButton pending={test.isPending} off={!ready()} onClick={() => test.mutate()}>
                  {t("homePage.test")}
                </ActionButton>
              </Show>
              <Show when={changed()}>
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
            {t(changed() ? "homePage.previewDraft" : "homePage.previewLive")}{" "}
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
            <Show when={versions.data?.items}>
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
        open={askingOld()}
        onOpenChange={(now) => {
          setAskingOld(now);
          if (now) return;
          focusNext = HISTORY;
          setLookingBack(true);
        }}
        title={t("homePage.oldDraftTitle")}
        description={t("homePage.oldDraft")}
        confirmLabel={t("homePage.publishAnyway")}
        cancelLabel={t("homePage.lookFirst")}
        returnFocus={returnFocus}
        onConfirm={() => {
          setAskingOld(false);
          publish.mutate();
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
