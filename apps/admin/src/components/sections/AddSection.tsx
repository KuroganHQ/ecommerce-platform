import {
  Alert,
  Badge,
  Button,
  buttonClass,
  Dialog,
  EmptyState,
  Icon,
  type IconName,
  linkClass,
  SearchBox,
  Tabs,
  TextField,
} from "@platform/ui";
import { A, useNavigate } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { errorMessage, locale, plural, t } from "../../i18n/index.ts";
import {
  type Addable,
  CATEGORIES,
  type Category,
  categoryOf,
  isUsedUp,
  keyOf,
  matches,
} from "../../lib/add-section.ts";
import { useAiUsage } from "../../lib/ai.ts";
import { api, tenantHeader, unwrap } from "../../lib/api.ts";
import { shownText } from "../../lib/component-form.ts";
import {
  blankSection,
  componentSection,
  MAX_SECTIONS,
  MOST,
  type SectionForm,
} from "../../lib/home-page.ts";
import { tenantKey, useMembership } from "../../lib/me.ts";
import { ActionButton } from "../ActionButton.tsx";
import { typeName } from "../home/names.ts";

const PICTURES = import.meta.glob<string>("../../assets/sections/*.webp", {
  eager: true,
  import: "default",
  query: "?url",
});
const pictureOf = (key: string) => PICTURES[`../../assets/sections/${key}.webp`];
const SIGNS: Record<Category, IconName> = {
  banner: "bullhorn",
  text: "document",
  media: "image",
  products: "package",
  trust: "star",
  contact: "mail",
  other: "flow-ai",
};
const MAX_BELOW_HERO = MAX_SECTIONS - 1;
const WISH_MAX = 1000;
const TO_THEMES = "add-section-themes";

interface Sections {
  available: readonly Addable[];
  used: readonly SectionForm[];
  onAdd: (section: SectionForm) => void;
}

export function AddSection(
  props: Sections & {
    open: boolean;
    onClose: () => void;
    returnFocus?: () => HTMLElement | null | undefined;
  },
) {
  const [making, setMaking] = createSignal(false);
  createEffect(() => props.open && setMaking(false));
  return (
    <Dialog
      open={props.open}
      size="lg"
      placement="top"
      onOpenChange={(open) => !open && props.onClose()}
      returnFocus={props.returnFocus}
      title={t(making() ? "addSection.make" : "homePage.add")}
      closeLabel={t("common.close")}
    >
      <Show when={!making()} fallback={<MakeOwn onBack={() => setMaking(false)} />}>
        <Choose
          available={props.available}
          used={props.used}
          onAdd={props.onAdd}
          onMake={() => setMaking(true)}
        />
      </Show>
    </Dialog>
  );
}

function Choose(props: Sections & { onMake: () => void }) {
  const header = tenantHeader();
  const libraryKey = tenantKey("theme-components");
  const versionsKey = tenantKey("theme-revisions");
  const { can } = useMembership();
  const qc = useQueryClient();
  const [search, setSearch] = createSignal("");
  const [tab, setTab] = createSignal<Category | "all" | "own">("all");

  const library = createQuery(() => ({
    queryKey: libraryKey,
    queryFn: () => unwrap(api.GET("/admin/v1/themes/components", { params: { header } })),
    staleTime: 0,
  }));
  const missing = () => library.data?.missing ?? [];
  const version = () => library.data?.version;
  const get = createMutation(() => ({
    mutationFn: () =>
      unwrap(api.POST("/admin/v1/themes/revisions/components", { params: { header } })),
    onSuccess: (made) => {
      if (library.data) qc.setQueryData(libraryKey, { ...library.data, version: made });
      requestAnimationFrame(() => document.getElementById(TO_THEMES)?.focus());
      return qc.invalidateQueries({ queryKey: versionsKey });
    },
  }));

  const isOwn = (item: Addable) =>
    typeof item !== "string" && library.data?.ready_made.includes(item.key) === false;
  const nameOf = (item: Addable) =>
    typeof item === "string" ? typeName(item) : shownText(item.name, locale());
  const aboutOf = (item: Addable) =>
    typeof item === "string"
      ? t(`addSection.about.${item}`)
      : shownText(item.description ?? {}, locale());
  const inTab = (item: Addable) =>
    tab() === "all" || (tab() === "own" ? isOwn(item) : categoryOf(item) === tab());
  const found = createMemo(() => {
    const shown = props.available.filter((item) => {
      const kind = t(`addSection.categories.${categoryOf(item)}`);
      return inTab(item) && matches(search(), [nameOf(item), aboutOf(item), kind]);
    });
    const usedUp = (item: Addable) => Number(isUsedUp(item, props.used));
    return shown.sort((a, b) => usedUp(a) - usedUp(b));
  });
  const tabs = createMemo(() => [
    { value: "all", label: t("addSection.all") },
    ...(props.available.some(isOwn) ? [{ value: "own", label: t("addSection.own") }] : []),
    ...CATEGORIES.filter((c) => props.available.some((item) => categoryOf(item) === c)).map(
      (value) => ({ value, label: t(`addSection.categories.${value}`) }),
    ),
  ]);
  const full = () => props.used.length >= MAX_BELOW_HERO;
  const add = (item: Addable) =>
    props.onAdd(typeof item === "string" ? blankSection(item) : componentSection(item));

  const list = () => (
    <Show
      when={found().length > 0}
      fallback={
        <EmptyState title={t("addSection.nothing")} description={t("addSection.nothingHint")} />
      }
    >
      <ul class="grid grid-cols-2 gap-3 md:grid-cols-3 md:gap-4">
        <For each={found()}>
          {(item) => {
            const about = `add-${keyOf(item)}`;
            const usedUp = () => isUsedUp(item, props.used);
            return (
              <li>
                <button
                  type="button"
                  class="flex h-full w-full flex-col overflow-hidden rounded-lg border border-border bg-card text-left enabled:hover:border-input enabled:hover:shadow-raised disabled:opacity-60"
                  aria-label={nameOf(item)}
                  aria-describedby={isOwn(item) ? `${about}-own ${about}` : about}
                  disabled={full() || usedUp()}
                  onClick={() => add(item)}
                >
                  <Show
                    when={!isOwn(item) && pictureOf(keyOf(item))}
                    fallback={
                      <span class="grid aspect-[8/5] w-full place-items-center border-b border-border bg-muted text-muted-foreground">
                        <Icon name={SIGNS[categoryOf(item)]} size={24} />
                      </span>
                    }
                  >
                    {(picture) => (
                      <img
                        src={picture()}
                        alt=""
                        width="480"
                        height="300"
                        loading="lazy"
                        class="aspect-[8/5] w-full border-b border-border object-cover"
                      />
                    )}
                  </Show>
                  <span class="flex flex-1 flex-col gap-1 p-3">
                    <span class="flex flex-wrap items-center gap-x-2 gap-y-1 font-semibold text-heading">
                      {nameOf(item)}
                      <Show when={isOwn(item)}>
                        <span id={`${about}-own`}>
                          <Badge tone="info">{t("addSection.own")}</Badge>
                        </span>
                      </Show>
                    </span>
                    <span id={about} class="text-sm text-muted-foreground">
                      {usedUp() && typeof item === "string"
                        ? t("addSection.usedUp", { max: MOST[item] })
                        : aboutOf(item)}
                    </span>
                  </span>
                </button>
              </li>
            );
          }}
        </For>
      </ul>
    </Show>
  );

  return (
    <>
      <Show when={full()}>
        <Alert tone="info">{t("addSection.full", { max: MAX_SECTIONS })}</Alert>
      </Show>
      <Show when={missing().length > 0}>
        <Alert
          tone="info"
          live
          title={plural("addSection.newTitle", missing().length)}
          actions={
            <Show
              when={version()}
              fallback={
                <Show when={can("admin")}>
                  <ActionButton
                    off={get.isPending}
                    pending={get.isPending}
                    onClick={() => get.mutate()}
                  >
                    {t("addSection.get")}
                  </ActionButton>
                </Show>
              }
            >
              <A id={TO_THEMES} href="/themes" class={buttonClass({})}>
                {t("addSection.openThemes")}
              </A>
            </Show>
          }
        >
          <Show
            when={version()}
            fallback={
              <>
                {t("addSection.newText", {
                  names: missing()
                    .map((c) => shownText(c.name, locale()))
                    .join(", "),
                })}{" "}
                {t(can("admin") ? "addSection.newSafe" : "addSection.askAdmin")}
              </>
            }
          >
            {(v) => t("addSection.newVersion", { number: v().number })}
          </Show>
          <Show when={get.error}>
            {(error) => <p class="mt-1 font-semibold">{errorMessage(error())}</p>}
          </Show>
        </Alert>
      </Show>
      <SearchBox
        label={t("addSection.search")}
        placeholder={t("addSection.search")}
        clearLabel={t("addSection.clear")}
        value={search()}
        onChange={setSearch}
      />
      <Tabs
        label={t("addSection.kinds")}
        items={tabs()}
        value={tab()}
        onChange={(value) => setTab(value as Category)}
        panel={list}
      />
      <div class="flex flex-wrap items-center justify-between gap-3 rounded-lg bg-muted p-4">
        <div class="min-w-0 flex-1 basis-60">
          <p class="font-semibold text-heading">{t("addSection.makeTitle")}</p>
          <p class="text-sm text-muted-foreground">
            {t(can("admin") ? "addSection.makeText" : "addSection.makeAdmin")}
          </p>
        </div>
        <Show when={can("admin")}>
          <Button icon="flow-ai" onClick={props.onMake}>
            {t("addSection.make")}
          </Button>
        </Show>
      </div>
    </>
  );
}

function MakeOwn(props: { onBack: () => void }) {
  const navigate = useNavigate();
  const usage = useAiUsage();
  const [wish, setWish] = createSignal("");
  const off = () => usage.data?.provider === "disabled";
  const spent = () => usage.data && usage.data.tokens_used >= usage.data.tokens_quota;
  const go = (e: SubmitEvent) => {
    e.preventDefault();
    if (!wish().trim()) return;
    navigate("/themes/edit", {
      state: { aiPrompt: t("addSection.request", { wish: wish().trim() }), separate: true },
    });
  };
  return (
    <form class="flex flex-col gap-4" onSubmit={go}>
      <Show when={off() || spent()}>
        <Alert
          tone="warning"
          actions={
            <Show when={!off()}>
              <A href="/settings/ai" class={buttonClass({})}>
                {t("ai.seeUsage")}
              </A>
            </Show>
          }
        >
          {t(off() ? "homePage.aiOff" : "ai.quotaExceeded")}
        </Alert>
      </Show>
      <TextField
        multiline
        required
        label={t("addSection.wish")}
        description={t("addSection.wishHint")}
        placeholder={t("addSection.wishExample")}
        maxLength={WISH_MAX}
        inputClass="min-h-28"
        value={wish()}
        onChange={setWish}
      />
      <ol class="flex list-decimal flex-col gap-1 pl-5 text-sm text-muted-foreground">
        <li>{t("addSection.step1")}</li>
        <li>{t("addSection.step2")}</li>
        <li>{t("addSection.step3")}</li>
      </ol>
      <p class="text-sm">
        <A href="/themes/code" class={linkClass}>
          {t("addSection.byHand")}
        </A>
      </p>
      <div class="flex flex-wrap justify-end gap-2">
        <Button onClick={props.onBack}>{t("common.back")}</Button>
        <Button type="submit" variant="confirm" icon="flow-ai" disabled={Boolean(off() || spent())}>
          {t("addSection.continue")}
        </Button>
      </div>
    </form>
  );
}
