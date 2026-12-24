import {
  Alert,
  Badge,
  Button,
  Card,
  Collapse,
  EmptyState,
  linkClass,
  Spinner,
  showToast,
  Tabs,
  TextField,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { type Accessor, createMemo, createSignal, For, type JSX, Show } from "solid-js";
import { ContentAsset } from "../components/ContentAsset.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { SaveBar } from "../components/SaveBar.tsx";
import { PreviewFrame } from "../components/theme/Preview.tsx";
import { formatDateTime, languageInText, languageName, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { refusal } from "../lib/content-api.ts";
import { HERO_FIELDS } from "../lib/experiments.ts";
import {
  emptyShows,
  HERO_LIMITS,
  type HeroForm,
  heroForm,
  heroInput,
  sameHero,
} from "../lib/home-page.ts";
import { tenantKey, useMembership } from "../lib/me.ts";

type Editor = Schemas["HomeEditor"];
type Version = Schemas["HomeVersion"];
type Header = ReturnType<typeof tenantHeader>;
type Edits = { form: HeroForm; winnerSince: Editor["winner_since"] };

const sameList = (a: string[], b: string[]) => a.join() === b.join();

function ActionButton(props: {
  onClick?: () => void;
  submit?: boolean;
  small?: boolean;
  off: boolean;
  pending: boolean;
  label?: string;
  children: JSX.Element;
}) {
  return (
    <Button
      type={props.submit ? "submit" : "button"}
      variant={props.submit ? "confirm" : "default"}
      size={props.small ? "small" : "medium"}
      aria-label={props.label}
      aria-disabled={props.off}
      aria-busy={props.pending}
      class={props.off && !props.pending ? "opacity-60" : ""}
      onClick={() => !props.off && props.onClick?.()}
    >
      <Show when={props.pending}>
        <Spinner size="sm" />
      </Show>
      {props.children}
    </Button>
  );
}

export default function HomePage() {
  const qc = useQueryClient();
  const { can } = useMembership();
  const home = createQuery(() => ({
    queryKey: tenantKey("home"),
    queryFn: () => unwrap(api.GET("/admin/v1/home", { params: { header: tenantHeader() } })),
    refetchOnWindowFocus: "always" as const,
  }));
  const versions = createQuery(() => ({
    queryKey: tenantKey("home-versions"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/home/versions", { params: { header: tenantHeader() } })),
  }));
  const [edits, setEdits] = createSignal<Edits>();
  const [language, setLanguage] = createSignal("");
  const [preview, setPreview] = createSignal<{ url: string; form: HeroForm; locale: string }>();
  const [error, setError] = createSignal<string>();
  let fields: HTMLFormElement | undefined;

  const form = () => edits()?.form ?? heroForm(home.data?.hero ?? {});
  const overtaken = () =>
    !!edits() && !!home.data && (home.data.winner_since ?? null) !== (edits()?.winnerSince ?? null);
  const current = (): Edits => edits() ?? { form: form(), winnerSince: home.data?.winner_since };
  const locked = () => !!home.data?.hero_test || overtaken();

  const changed = async (message: string) => {
    showToast({ title: message, closeLabel: t("common.close") });
    await Promise.all([home.refetch(), versions.refetch()]);
  };
  const failed = (e: unknown) => {
    setError(refusal(e));
    void qc.invalidateQueries({ queryKey: tenantKey("home") });
  };
  const saveDraft = (header: Header, form: HeroForm, winner_since: Editor["winner_since"]) =>
    unwrap(
      api.PUT("/admin/v1/home/draft", {
        params: { header },
        body: { hero: heroInput(form), winner_since },
      }),
    );
  const show = createMutation(() => ({
    mutationFn: async (asked: Edits & { locale: string }) => {
      setError(undefined);
      const header = tenantHeader();
      await saveDraft(header, asked.form, asked.winnerSince);
      const link = await unwrap(
        api.POST("/admin/v1/home/preview", {
          params: { header },
          body: { locale: asked.locale },
        }),
      );
      setPreview({ ...asked, url: link.url });
      document.getElementById("home-preview")?.scrollIntoView({ block: "nearest" });
    },
    onError: failed,
  }));
  const publish = createMutation(() => ({
    mutationFn: async (sent: Edits) => {
      setError(undefined);
      const header = tenantHeader();
      const draft = await saveDraft(header, sent.form, sent.winnerSince);
      await unwrap(
        api.POST("/admin/v1/home/publish", { params: { header }, body: { draft: draft.id } }),
      );
      await changed(t("homePage.published"));
      if (edits() === sent) setEdits(undefined);
    },
    onError: failed,
  }));
  const restore = createMutation(() => ({
    mutationFn: async (v: Version) => {
      setError(undefined);
      await unwrap(
        api.POST("/admin/v1/home/versions/{id}/restore", {
          params: { header: tenantHeader(), path: { id: v.id } },
        }),
      );
      await changed(t("homePage.restored"));
    },
    onError: failed,
  }));
  const busy = () => show.isPending || publish.isPending || restore.isPending;

  const previewState = () => {
    const p = preview();
    if (!p || !home.data) return "";
    const shown = { language: languageInText(p.locale) };
    if (!sameHero(p.form, form())) return t("homePage.previewOld");
    return sameHero(p.form, heroForm(home.data.hero))
      ? t("homePage.previewLive", shown)
      : t("homePage.previewDraft", shown);
  };

  const editor = (data: Accessor<Editor>) => {
    const [inPicture, setInPicture] = createSignal(false);
    const locales = createMemo(() => Object.keys(data().standard.title ?? {}), [], {
      equals: sameList,
    });
    const shown = () => language() || locales()[0] || "";
    const update = (patch: Partial<HeroForm>) => {
      if (locked()) return;
      const { form, winnerSince } = current();
      setEdits({ form: { ...form, ...patch }, winnerSince });
    };
    const hint = (texts: Record<string, string>, l: string, standard: string) =>
      ({ standard, other: t("homePage.otherLanguage"), none: undefined })[
        emptyShows(texts, l) ?? "none"
      ];
    const texts = (l: string) => (
      <div class="flex min-w-0 flex-col gap-5">
        <For each={HERO_FIELDS}>
          {(field) => (
            <TextField
              label={t(`homePage.${field}`)}
              description={hint(
                form()[field],
                l,
                t("homePage.standard", { text: data().standard[field]?.[l] ?? "" }),
              )}
              value={form()[field][l] ?? ""}
              onChange={(v) => update({ [field]: { ...form()[field], [l]: v } })}
              maxLength={HERO_LIMITS[field]}
              multiline={field === "subtitle"}
              readOnly={locked()}
            />
          )}
        </For>
        <Show when={form().image}>
          <TextField
            label={t("homePage.alt")}
            description={hint(form().alt, l, t("homePage.altHint"))}
            value={form().alt[l] ?? ""}
            onChange={(v) => update({ alt: { ...form().alt, [l]: v } })}
            maxLength={300}
            readOnly={locked()}
          />
        </Show>
      </div>
    );
    const tabs = createMemo(() =>
      locales().map((l) => ({ value: l, label: languageName(l), content: () => texts(l) })),
    );
    return (
      <form
        ref={fields}
        class="flex flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          const sent = edits();
          if (sent && !locked() && !busy()) publish.mutate(sent);
        }}
      >
        <Show when={data().hero_test}>
          {(test) => (
            <Alert tone="warning" live title={t("homePage.lockedTitle")}>
              {t("homePage.locked", { name: test().name })}{" "}
              <Show when={can("admin")}>
                <A href={`/experiments/${test().id}`} class={linkClass}>
                  {t("homePage.openTest")}
                </A>
              </Show>
            </Alert>
          )}
        </Show>
        <Show when={overtaken()}>
          <Alert
            tone="warning"
            live
            title={t("homePage.overtakenTitle")}
            actions={
              <Button
                onClick={() => {
                  setEdits(undefined);
                  fields?.querySelector<HTMLElement>("[role=tabpanel] input")?.focus();
                }}
              >
                {t("homePage.overtakenAction")}
              </Button>
            }
          >
            {t("homePage.overtaken")}
          </Alert>
        </Show>
        <Card labelledBy="hero-h" title={t("homePage.hero")} description={t("homePage.heroHint")}>
          <div class="flex flex-col gap-6">
            <fieldset
              disabled={locked() && !inPicture()}
              class="min-w-0"
              onFocusIn={() => setInPicture(true)}
              onFocusOut={() => setInPicture(false)}
            >
              <ContentAsset
                label={t("homePage.image")}
                value={form().image}
                onChange={(image) => update({ image })}
              />
              <p class="mt-2 text-sm text-muted-foreground">{t("homePage.imageHint")}</p>
            </fieldset>
            <Tabs
              label={t("homePage.languages")}
              value={shown()}
              onChange={setLanguage}
              items={tabs()}
            />
          </div>
        </Card>
        <Show when={!overtaken() && error()}>
          {(message) => <Alert tone="error">{message()}</Alert>}
        </Show>
        <SaveBar>
          <ActionButton submit pending={publish.isPending} off={locked() || busy() || !edits()}>
            {t("homePage.publish")}
          </ActionButton>
          <ActionButton
            pending={show.isPending}
            off={locked() || busy()}
            onClick={() => show.mutate({ ...current(), locale: shown() })}
          >
            {t("homePage.preview")}
          </ActionButton>
        </SaveBar>
      </form>
    );
  };

  const history = (items: Accessor<Version[]>) => {
    const ids = createMemo(() => items().map((v) => v.id), [], { equals: sameList });
    return (
      <ul class="divide-y divide-border">
        <For each={ids()}>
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
                  </div>
                  <Show when={i() > 0}>
                    <ActionButton
                      small
                      label={t("homePage.restoreFrom", { date: formatDateTime(v().published_at) })}
                      pending={restore.isPending && restore.variables?.id === id}
                      off={busy() || !!home.data?.hero_test}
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

  return (
    <>
      <PageHeader title={t("homePage.pageTitle")} description={t("homePage.intro")} />
      <div class="grid items-start gap-4 @4xl:grid-cols-2">
        <div class="min-w-0">
          <QueryState query={home}>{() => null}</QueryState>
          <Show when={home.data}>{editor}</Show>
        </div>
        <Card labelledBy="home-preview" title={t("homePage.preview")} class="@4xl:row-span-2">
          <p
            role="status"
            data-testid="preview-state"
            class="mb-3 text-sm text-muted-foreground empty:hidden"
          >
            {previewState()}
          </p>
          <Show
            when={preview()}
            fallback={
              <EmptyState
                icon="template"
                title={t("homePage.previewEmpty")}
                description={t("homePage.previewHint")}
              />
            }
          >
            {(p) => <PreviewFrame title={t("homePage.preview")} url={p().url} />}
          </Show>
        </Card>
        <section
          aria-label={t("homePage.history")}
          class="min-w-0 rounded-lg border border-border px-4 py-2"
        >
          <Collapse summary={t("homePage.history")}>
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
    </>
  );
}
