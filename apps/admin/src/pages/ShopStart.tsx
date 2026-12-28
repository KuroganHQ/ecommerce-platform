import {
  Alert,
  Badge,
  Button,
  buttonClass,
  Card,
  Checkbox,
  ConfirmDialog,
  errorClass,
  FieldGroup,
  Icon,
  linkClass,
  SegmentedControl,
  Spinner,
  TextField,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, For, Index, type JSX, Match, Show, Switch } from "solid-js";
import { failureReason, UsageLink } from "../components/assistant/parts.tsx";
import { headingOf } from "../components/home/names.ts";
import { PageHeader, QueryState, showSection } from "../components/Page.tsx";
import { sanitizeHtml } from "../components/RichText.tsx";
import { valueName } from "../components/theme/LookFields.tsx";
import { PreviewFrame, previewLinkQuery } from "../components/theme/Preview.tsx";
import { PublishDialog } from "../components/theme/PublishDialog.tsx";
import { contentLocales, errorMessage, languageName, t } from "../i18n/index.ts";
import { type ShopStart as Start, useAiUsage, useShopStart } from "../lib/ai.ts";
import { ApiError, api, type Schemas, submission, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";
import { useThemePresets, useThemeVersions } from "../lib/queries.ts";
import { fontName, PENDING } from "../lib/themes.ts";

type Part = Schemas["ShopStartPart"];
type Asked = { id: string; part: Part };
type Theme = NonNullable<Start["theme"]>;
type HomePage = NonNullable<Start["home"]>;
type Product = Start["products"][number];

const PRODUCT_FIELDS = 3;

export default function ShopStart() {
  const start = useShopStart();
  const [changing, setChanging] = createSignal(false);
  const [said, setSaid] = createSignal("");
  let before: string | undefined;
  createEffect(() => {
    const now = start.data?.proposal?.status;
    if (before === "pending" && now === "ready") setSaid(t("shopStart.ready"));
    before = now;
  });
  const asked = () => start.data?.proposal ?? undefined;
  const written = () => {
    const proposal = asked();
    return !changing() && proposal?.status === "ready" ? proposal : undefined;
  };
  return (
    <>
      <PageHeader
        title={t("shopStart.title")}
        description={t("shopStart.lead")}
        back={{ href: "/", label: t("nav.home") }}
      />
      <p role="status" class="sr-only">
        {said()}
      </p>
      <Show when={start.data} fallback={<QueryState query={start}>{() => null}</QueryState>}>
        <Switch
          fallback={
            <Request
              asked={asked()}
              onCancel={changing() ? () => setChanging(false) : undefined}
              onAsked={() => setChanging(false)}
            />
          }
        >
          <Match when={!changing() && asked()?.status === "pending"}>
            <Card class="max-w-3xl">
              <p role="status" class="flex items-center gap-3">
                <Spinner size="sm" />
                {t("shopStart.writing")}
              </p>
            </Card>
          </Match>
          <Match when={written()}>
            {(proposal) => <Proposal start={proposal()} onChange={() => setChanging(true)} />}
          </Match>
        </Switch>
      </Show>
    </>
  );
}

function Request(props: {
  asked: Start | undefined;
  onCancel: (() => void) | undefined;
  onAsked: () => void;
}) {
  const qc = useQueryClient();
  const usage = useAiUsage();
  const [description, setDescription] = createSignal(props.asked?.input.description ?? "");
  const [names, setNames] = createSignal(
    Array.from({ length: PRODUCT_FIELDS }, (_, i) => props.asked?.input.products?.[i] ?? ""),
  );
  const [checked, setChecked] = createSignal(false);
  const tooShort = () => description().trim().length < 10;
  const form = submission();
  const ask = createMutation(() => ({
    mutationFn: () => {
      const body = {
        description: description().trim(),
        products: names()
          .map((name) => name.trim())
          .filter(Boolean),
      };
      return unwrap(
        api.POST("/admin/v1/ai/shop-start", { params: { header: form.header(body) }, body }),
      );
    },
    onSuccess: (proposal: Start) => {
      form.done();
      qc.setQueryData(tenantKey("shop-start"), { proposal });
      props.onAsked();
    },
    onError: () => void qc.invalidateQueries({ queryKey: tenantKey("ai-usage") }),
  }));
  const failed = () => {
    if (ask.isError) return ask.error instanceof ApiError ? ask.error.code : "network";
    const { status, error } = props.asked ?? {};
    return status === "failed" ? (error ?? "internal_error") : undefined;
  };
  const without = () => {
    const now = usage.data;
    if (now?.provider === "disabled" || failed() === "service_unavailable") return "off";
    const usedUp = now && now.tokens_used >= now.tokens_quota;
    return usedUp || failed() === "ai_quota_exceeded" ? "usedUp" : undefined;
  };
  return (
    <Show when={!without()} fallback={<ByHand why={without() ?? "off"} />}>
      <form
        class="flex max-w-3xl flex-col gap-4"
        novalidate
        onSubmit={(e) => {
          e.preventDefault();
          setChecked(true);
          if (tooShort()) e.currentTarget.querySelector("textarea")?.focus();
          else if (!ask.isPending) ask.mutate();
        }}
      >
        <Show when={failed()}>
          {(code) => (
            <Alert tone="error" title={t("shopStart.failed")}>
              {ask.isError ? errorMessage(ask.error) : failureReason(code())}
            </Alert>
          )}
        </Show>
        <Card>
          <div class="flex flex-col gap-6">
            <TextField
              label={t("shopStart.description")}
              description={t("shopStart.descriptionHint")}
              value={description()}
              onChange={setDescription}
              multiline
              rows={5}
              maxLength={1500}
              required
              error={checked() && tooShort() && t("shopStart.descriptionMissing")}
            />
            <FieldGroup legend={t("shopStart.products")} description={t("shopStart.productsHint")}>
              <div class="flex flex-col gap-4">
                <Index each={names()}>
                  {(name, i) => (
                    <TextField
                      label={t("shopStart.product", { number: i + 1 })}
                      value={name()}
                      onChange={(v) =>
                        setNames((all) => all.map((old, at) => (at === i ? v : old)))
                      }
                      maxLength={200}
                    />
                  )}
                </Index>
              </div>
            </FieldGroup>
            <p class="max-w-prose text-sm text-muted-foreground">{t("shopStart.nothingMadeUp")}</p>
          </div>
        </Card>
        <div class="flex flex-wrap gap-3">
          <Button type="submit" variant="confirm" loading={ask.isPending} class="max-sm:w-full">
            {t("shopStart.ask")}
          </Button>
          <Show when={props.onCancel}>
            {(cancel) => (
              <Button class="max-sm:w-full" onClick={() => cancel()()}>
                {t("shopStart.backToProposal")}
              </Button>
            )}
          </Show>
        </div>
      </form>
    </Show>
  );
}

function ByHand(props: { why: "off" | "usedUp" }) {
  const ways = [
    { href: "/themes", text: t("shopStart.byHand.theme") },
    { href: "/home-page", text: t("shopStart.byHand.home") },
    { href: "/products/new", text: t("shopStart.byHand.product") },
  ];
  return (
    <div class="flex max-w-3xl flex-col gap-4">
      <Alert tone="warning" title={t(`shopStart.byHand.${props.why}`)}>
        {t("shopStart.byHand.lead")}{" "}
        <Show when={props.why === "usedUp"}>
          <UsageLink />
        </Show>
      </Alert>
      <Card padding="none">
        <ul class="divide-y divide-border">
          <For each={ways}>
            {(way) => (
              <li>
                <A
                  href={way.href}
                  class="flex min-h-row items-center justify-between gap-4 px-4 py-2.5 text-sm font-semibold text-heading -outline-offset-3 hover:bg-subtle sm:px-5"
                >
                  {way.text}
                  <Icon name="chevron-right" class="shrink-0 text-muted-foreground" />
                </A>
              </li>
            )}
          </For>
        </ul>
      </Card>
    </div>
  );
}

function Proposal(props: { start: Start; onChange: () => void }) {
  const usage = useAiUsage();
  const next = () => {
    const { theme, home, products } = props.start;
    if (theme && !theme.approved) return "theme";
    if (home && !home.approved) return "home";
    return products.findIndex((p) => !p.product_id);
  };
  return (
    <div class="flex max-w-3xl flex-col gap-4">
      <Alert
        tone="info"
        title={t("shopStart.onlyApproved")}
        actions={<Button onClick={props.onChange}>{t("shopStart.changeRequest")}</Button>}
      >
        {t("shopStart.approveParts")} {t("shopStart.writtenByAi")}
        <Show when={props.start.numbers_removed}> {t("shopStart.numbersRemoved")}</Show>{" "}
        <Badge tone="info">{t(usage.data?.provider === "fake" ? "ai.demo" : "ai.aiLabel")}</Badge>
      </Alert>
      <Show when={props.start.theme}>
        {(theme) => <ThemeCard start={props.start} theme={theme()} next={next() === "theme"} />}
      </Show>
      <Show when={props.start.home}>
        {(home) => <HomeCard start={props.start} home={home()} next={next() === "home"} />}
      </Show>
      <Index each={props.start.products}>
        {(product, i) => (
          <ProductCard start={props.start} product={product()} number={i} next={next() === i} />
        )}
      </Index>
      <A href="/" class={buttonClass({}, "self-start max-sm:w-full")}>
        {t("firstSteps.goOn")}
      </A>
    </div>
  );
}

function useApprove(start: () => Start, heading: string, changed: string[]) {
  const qc = useQueryClient();
  const [asked, setQuestion] = createSignal<Asked>();
  const question = () => (asked()?.id === start().id ? asked() : undefined);
  const approve = createMutation(() => ({
    mutationFn: ({ id, part }: Asked) =>
      unwrap(
        api.POST("/admin/v1/ai/shop-start/{id}/approve", {
          params: { header: tenantHeader(), path: { id } },
          body: part,
        }),
      ),
    onSuccess: async () => {
      await qc.invalidateQueries({ queryKey: tenantKey("shop-start") });
      setQuestion(undefined);
      for (const key of changed) void qc.invalidateQueries({ queryKey: tenantKey(key) });
      requestAnimationFrame(() => showSection(heading));
    },
    onError: (error: unknown, sent) => {
      const asks = error instanceof ApiError && error.code === "shop_has_content";
      setQuestion(asks ? sent : undefined);
      void qc.invalidateQueries({ queryKey: tenantKey("shop-start") });
    },
  }));
  const problem = () => {
    const { error } = approve;
    if (!error || (error instanceof ApiError && error.code === "shop_has_content"))
      return undefined;
    return errorMessage(error);
  };
  const send = (part: Part) => approve.mutate({ id: start().id, part });
  return { approve, send, question, setQuestion, problem };
}

type Approval = ReturnType<typeof useApprove>;

function Problem(props: { of: Approval }) {
  return (
    <Show when={props.of.problem()}>
      {(problem) => (
        <Alert tone="error" title={t("shopStart.notApproved")}>
          {problem()}
        </Alert>
      )}
    </Show>
  );
}

function Question(props: { of: Approval; title: string; description: string; confirm: string }) {
  return (
    <ConfirmDialog
      open={Boolean(props.of.question())}
      onOpenChange={(open) =>
        !open && !props.of.approve.isPending && props.of.setQuestion(undefined)
      }
      title={props.title}
      description={props.description}
      confirmLabel={props.confirm}
      cancelLabel={t("common.cancel")}
      pending={props.of.approve.isPending}
      onConfirm={() => {
        const asked = props.of.question();
        if (asked)
          props.of.approve.mutate({ ...asked, part: { ...asked.part, replace: true } as Part });
      }}
    />
  );
}

function Done(props: { children: JSX.Element; link?: JSX.Element }) {
  return (
    <div class="flex flex-wrap items-center gap-x-4 gap-y-2">
      <p class="flex items-center gap-2.5 font-semibold text-heading">
        <Icon name="check-circle" class="shrink-0 text-success-600" />
        {props.children}
      </p>
      {props.link}
    </div>
  );
}

function ApproveTexts(props: {
  start: Start;
  toCheck: HomePage["to_check"];
  confirmation: string;
  hasTexts: boolean;
  next: boolean;
  pending: boolean;
  label: string;
  name?: string;
  onApprove: (textsChecked: boolean) => void;
}) {
  const [confirmed, setConfirmed] = createSignal<string>();
  const [refused, setRefused] = createSignal(false);
  const checked = () => confirmed() === props.start.id;
  let box: HTMLDivElement | undefined;
  return (
    <>
      <Show when={props.toCheck.length > 0}>
        <Alert tone="warning" title={t("shopStart.toCheck")}>
          <ul class="list-disc pl-5">
            <For each={props.toCheck}>{(s) => <li lang={s.language}>{s.text}</li>}</For>
          </ul>
        </Alert>
      </Show>
      <Show when={props.hasTexts}>
        <div ref={box}>
          <Checkbox
            label={props.confirmation}
            description={props.toCheck.length > 0 ? t("shopStart.toCheckAbove") : undefined}
            checked={checked()}
            onChange={(on) => setConfirmed(on ? props.start.id : undefined)}
          />
          <Show when={refused() && !checked()}>
            <p role="alert" class={errorClass}>
              {t("shopStart.textsUnchecked")}
            </p>
          </Show>
        </div>
      </Show>
      <Button
        variant={props.next ? "confirm" : "default"}
        class="self-start max-sm:w-full"
        aria-label={props.name}
        loading={props.pending}
        onClick={() => {
          if (props.hasTexts && !checked()) {
            setRefused(true);
            box?.querySelector("input")?.focus();
          } else props.onApprove(checked());
        }}
      >
        {props.label}
      </Button>
    </>
  );
}

const cardClass = "flex flex-col gap-4";

function ThemeCard(props: { start: Start; theme: Theme; next: boolean }) {
  const versions = useThemeVersions();
  const live = () => versions.data?.items.find((r) => r.active);
  const gallery = useThemePresets(() => live()?.id);
  const preset = () => gallery.data?.items.find((p) => p.key === props.theme.preset);
  const name = () => headingOf(preset()?.name ?? {}, contentLocales()) || props.theme.preset;
  const colors = () => Object.entries(props.theme.look.colors ?? {});
  const fonts = () => Object.entries(props.theme.look.fonts ?? {});
  const hasLook = () => colors().length + fonts().length > 0;
  const [withLook, setWithLook] = createSignal(true);
  const approval = useApprove(() => props.start, "start-theme", ["theme-revisions", "look"]);
  const part = (): Part => ({
    part: "theme",
    with_look: hasLook() && withLook(),
    replace: false,
  });
  const press = () => approval.send(part());
  const revision = () => props.theme.approved?.revision_id ?? undefined;
  const version = () => versions.data?.items.find((r) => r.id === revision());
  const failed = () => version()?.status === "failed";
  const inUse = () => gallery.data?.current === props.theme.preset;
  const [previewing, setPreviewing] = createSignal(false);
  const [publishing, setPublishing] = createSignal(false);
  const [refused, setRefused] = createSignal<string>();
  const [publishError, setPublishError] = createSignal<string>();
  const preview = createQuery(() => ({
    ...previewLinkQuery(version()?.id),
    enabled: previewing() && version()?.status === "ready",
  }));
  return (
    <Card labelledBy="start-theme" title={t("shopStart.theme", { name: name() })}>
      <div class={cardClass}>
        <div class="flex flex-col gap-4 @lg:flex-row">
          <Show when={preset()}>
            {(shown) => (
              <img
                src={shown().picture}
                alt=""
                width="640"
                height="480"
                class="aspect-[4/3] w-full self-start rounded-md border border-border object-cover object-top @lg:w-64"
              />
            )}
          </Show>
          <div class="flex min-w-0 flex-1 flex-col gap-3 text-sm">
            <p>{headingOf(preset()?.audience ?? {}, contentLocales())}</p>
            <Show when={hasLook()} fallback={<p>{t("shopStart.themeOwnLook")}</p>}>
              <ul class="flex flex-col gap-2" aria-label={t("shopStart.look")}>
                <For each={colors()}>
                  {([key, value]) => (
                    <li class="flex items-center gap-2">
                      <span
                        aria-hidden="true"
                        class="size-6 shrink-0 rounded-sm border border-border"
                        style={{ "background-color": value }}
                      />
                      {valueName(`colors.${key}`)}
                      <span class="figures text-muted-foreground">{value}</span>
                    </li>
                  )}
                </For>
                <For each={fonts()}>
                  {([key, value]) => (
                    <li>
                      {valueName(`fonts.${key}`)}: {fontName(value)}
                    </li>
                  )}
                </For>
              </ul>
            </Show>
          </div>
        </div>
        <Problem of={approval} />
        <Show when={publishError()}>
          {(problem) => (
            <Alert tone="error" title={t("themes.actionFailed")}>
              {problem()}
            </Alert>
          )}
        </Show>
        <Switch>
          <Match when={!props.theme.approved || failed()}>
            <Show when={failed()}>
              <Alert tone="error" title={t("shopStart.buildFailed")}>
                <A href="/themes" class={linkClass}>
                  {t("themes.seeWhy")}
                </A>
              </Alert>
            </Show>
            <Show when={hasLook()}>
              <Checkbox
                label={t("shopStart.withLook")}
                checked={withLook()}
                onChange={setWithLook}
              />
            </Show>
            <Show when={!inUse()}>
              <p class="max-w-prose text-sm text-muted-foreground">{t("shopStart.buildTakes")}</p>
            </Show>
            <Button
              variant={props.next ? "confirm" : "default"}
              class="self-start max-sm:w-full"
              loading={approval.approve.isPending}
              onClick={press}
            >
              {t(inUse() ? "shopStart.publishLook" : "shopStart.prepareTheme")}
            </Button>
          </Match>
          <Match when={!revision() || version()?.active}>
            <Done
              link={
                <A href="/themes/look" class={linkClass}>
                  {t("shopStart.editLook")}
                </A>
              }
            >
              {t("shopStart.themeLive")}
            </Done>
          </Match>
          <Match when={version()?.status === "ready"}>
            <p class="max-w-prose text-sm">{t("shopStart.themeReady")}</p>
            <div class="flex flex-wrap gap-3">
              <Button
                variant="confirm"
                class="max-sm:w-full"
                onClick={() => {
                  setPublishError(undefined);
                  setPublishing(true);
                }}
              >
                {t("shopStart.publishTheme")}
              </Button>
              <Button
                class="max-sm:w-full"
                aria-expanded={previewing()}
                loading={preview.isFetching}
                onClick={() => setPreviewing((on) => !on)}
              >
                {t(previewing() ? "shopStart.hidePreview" : "themes.preview")}
              </Button>
            </div>
            <Show when={previewing() && preview.data}>
              {(link) => <PreviewFrame title={t("themes.preview")} url={link().url} />}
            </Show>
          </Match>
          <Match when={!version() || PENDING.has(version()?.status ?? "")}>
            <p role="status" class="flex max-w-prose items-start gap-2 text-sm">
              <span class="mt-1">
                <Spinner size="sm" />
              </span>
              {t("shopStart.building")}
            </p>
          </Match>
          <Match when={version()}>
            <Done
              link={
                <A href="/themes" class={linkClass}>
                  {t("themes.title")}
                </A>
              }
            >
              {t("shopStart.themeReplaced")}
            </Done>
          </Match>
        </Switch>
      </div>
      <Question
        of={approval}
        title={t("shopStart.replaceLookTitle")}
        description={t("shopStart.replaceLook")}
        confirm={t("shopStart.replaceLookConfirm")}
      />
      <PublishDialog
        version={publishing() ? version() : undefined}
        live={live()}
        refused={refused()}
        onRefused={setRefused}
        onAgain={press}
        onClose={() => setPublishing(false)}
        onPublished={() => requestAnimationFrame(() => showSection("start-theme"))}
        onFailed={(e) => setPublishError(errorMessage(e))}
      />
    </Card>
  );
}

const inLanguage = (texts: Record<string, string> | null | undefined, language: string) =>
  texts?.[language];

function HomeCard(props: { start: Start; home: HomePage; next: boolean }) {
  const languages = () => {
    const { hero, sections } = props.home;
    const texts = [
      hero.title,
      hero.subtitle,
      hero.cta,
      ...sections.map((s) => (s.type === "text_picture" ? s.heading : undefined)),
    ];
    const used = new Set(texts.flatMap((text) => Object.keys(text ?? {})));
    const known = contentLocales().filter((l) => used.has(l));
    return [...known, ...[...used].filter((l) => !known.includes(l))];
  };
  const [picked, setPicked] = createSignal<string>();
  const language = () => languages().find((l) => l === picked()) ?? languages()[0] ?? "cs";
  const approval = useApprove(() => props.start, "start-home", [
    "home",
    "home-live",
    "home-versions",
    "home-preview",
  ]);
  return (
    <Card labelledBy="start-home" title={t("shopStart.home")}>
      <div class={cardClass}>
        <Show when={languages().length > 1}>
          <SegmentedControl
            label={t("shopStart.language")}
            hideLabel
            options={languages().map((l) => ({ value: l, label: languageName(l) }))}
            value={language()}
            onChange={setPicked}
          />
        </Show>
        <div
          lang={language()}
          class="flex flex-col gap-4 rounded-md border border-border bg-subtle p-4"
        >
          <div class="flex flex-col items-start gap-2">
            <Show when={inLanguage(props.home.hero.title, language())}>
              {(text) => <p class="text-xl font-bold text-balance text-heading">{text()}</p>}
            </Show>
            <Show when={inLanguage(props.home.hero.subtitle, language())}>
              {(text) => <p>{text()}</p>}
            </Show>
            <Show when={inLanguage(props.home.hero.cta, language())}>
              {(text) => (
                <p class="rounded-md border border-border-strong px-3 py-1.5 text-sm font-semibold">
                  {text()}
                </p>
              )}
            </Show>
          </div>
          <For each={props.home.sections}>
            {(section) => (
              <Show when={section.type === "text_picture" && section}>
                {(shown) => (
                  <div class="flex flex-col gap-1">
                    <p class="font-semibold text-heading">
                      {inLanguage(shown().heading, language())}
                    </p>
                    <p class="text-sm whitespace-pre-line">
                      {inLanguage(shown().text, language())}
                    </p>
                  </div>
                )}
              </Show>
            )}
          </For>
        </div>
        <Problem of={approval} />
        <Show
          when={props.home.approved}
          fallback={
            <>
              <p class="max-w-prose text-sm text-muted-foreground">{t("shopStart.homeHint")}</p>
              <ApproveTexts
                start={props.start}
                toCheck={props.home.to_check}
                confirmation={t("shopStart.homeChecked")}
                hasTexts
                next={props.next}
                pending={approval.approve.isPending}
                label={t("shopStart.publishHome")}
                onApprove={(texts_checked) =>
                  approval.send({ part: "home", replace: false, texts_checked })
                }
              />
            </>
          }
        >
          <Done
            link={
              <A href="/home-page" class={linkClass}>
                {t("shopStart.editHome")}
              </A>
            }
          >
            {t("shopStart.homeLive")}
          </Done>
        </Show>
      </div>
      <Question
        of={approval}
        title={t("shopStart.replaceHomeTitle")}
        description={t("shopStart.replaceHome")}
        confirm={t("shopStart.replaceHomeConfirm")}
      />
    </Card>
  );
}

function ProductCard(props: { start: Start; product: Product; number: number; next: boolean }) {
  const heading = `start-product-${props.number}`;
  const approval = useApprove(() => props.start, heading, ["products", "todo"]);
  const hasTexts = () => Boolean(props.product.short_description || props.product.description_html);
  return (
    <Card labelledBy={heading} title={t("shopStart.draftOf", { name: props.product.name })}>
      <div class={cardClass}>
        <div class="flex flex-col gap-3 rounded-md border border-border bg-subtle p-4 text-sm [&_li]:ml-4 [&_li]:list-disc [&_p]:mb-1">
          <Show when={hasTexts()} fallback={<p>{t("shopStart.noText")}</p>}>
            <div lang={props.product.language}>
              <p class="font-semibold">{props.product.short_description}</p>
              <div innerHTML={sanitizeHtml(props.product.description_html)} />
            </div>
          </Show>
        </div>
        <Problem of={approval} />
        <Show
          when={props.product.product_id}
          fallback={
            <ApproveTexts
              start={props.start}
              toCheck={props.product.to_check}
              confirmation={t("shopStart.productChecked", { name: props.product.name })}
              hasTexts={hasTexts()}
              next={props.next}
              pending={approval.approve.isPending}
              label={t("shopStart.createDraft")}
              name={t("shopStart.createDraftOf", { name: props.product.name })}
              onApprove={(texts_checked) =>
                approval.send({ part: "product", number: props.number, texts_checked })
              }
            />
          }
        >
          {(id) => (
            <Done
              link={
                <A href={`/products/${id()}`} class={linkClass}>
                  {t("shopStart.finishDraft")}
                </A>
              }
            >
              {t("shopStart.draftMade")}
            </Done>
          )}
        </Show>
      </div>
    </Card>
  );
}
