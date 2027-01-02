import {
  Alert,
  Badge,
  Button,
  Card,
  Collapse,
  ConfirmDialog,
  Dialog,
  LoadingState,
  SelectField,
  showToast,
  Tabs,
  TextField,
} from "@platform/ui";
import { useNavigate, useParams } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  type JSX,
  Match,
  onCleanup,
  Show,
  Switch,
  untrack,
} from "solid-js";
import { DateTimeField } from "../components/DateTimeField.tsx";
import { EmailBlockEditor } from "../components/EmailBlockEditor.tsx";
import { PageHeader, QueryState, showSection } from "../components/Page.tsx";
import { ErrorText, ToPlans } from "../components/Plan.tsx";
import {
  locale as adminLocale,
  errorMessage,
  formatDateTime,
  languageName,
  plural,
  t,
} from "../i18n/index.ts";
import { formatNumber } from "../lib/analytics.ts";
import { api, type Schemas, submission, tenantHeader, unwrap } from "../lib/api.ts";
import { MEDIA_BASE } from "../lib/config.ts";
import {
  blankContent,
  type ContentProblem,
  campaignInput,
  campaignTimes,
  campaignTone,
  contentProblem,
  finishedContent,
  type LocaleContent,
  parseEmails,
  resultsKnown,
  starterContent,
  stillSending,
  withBucketPictures,
} from "../lib/marketing.ts";
import { tenantKey } from "../lib/me.ts";
import { fromLocalInput } from "../lib/money.ts";
import { useShopPlan } from "../lib/plan.ts";
import { CONTENT_LOCALES } from "../lib/product-form.ts";
import { useAudience, useMarkets, useSegments } from "../lib/queries.ts";
import { share } from "./Campaigns.tsx";

type Campaign = Schemas["Campaign"];
type Content = Record<string, LocaleContent>;

const RESULTS = ["sent", "clicked", "unsubscribed"] as const;
const PROBLEMS = ["bounced", "complained", "failed", "skipped", "uncertain"] as const;

/** Every editable language, the campaign's own content filled in. */
function fullContent(content: Content = {}): Content {
  return Object.fromEntries(CONTENT_LOCALES.map((l) => [l, content[l] ?? blankContent()]));
}

function problemText(p: ContentProblem): string {
  switch (p.kind) {
    case "no_content":
      return t("marketing.problemNoContent");
    case "subject":
      return t("marketing.problemSubject", { locale: languageName(p.locale) });
    case "blocks":
      return t("marketing.problemBlocks", { locale: languageName(p.locale) });
    case "block":
      return t("marketing.problemBlock", {
        locale: languageName(p.locale),
        n: String(p.index + 1),
      });
  }
}

/** Rendered email (the saved version) in a sandboxed frame: no scripts, no same-origin access. */
function CampaignPreview(props: { campaign: Campaign }) {
  const locales = () => Object.keys(props.campaign.content);
  const [locale, setLocale] = createSignal("");
  const [q, setQ] = createSignal("");
  const [subscriber, setSubscriber] = createSignal("");
  const lang = () => (locales().includes(locale()) ? locale() : (locales()[0] ?? "cs"));
  const found = createQuery(() => ({
    queryKey: tenantKey("subscriber-search", q().trim()),
    enabled: q().trim().length >= 2,
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/subscribers", {
          params: {
            header: tenantHeader(),
            query: { q: q().trim(), status: ["subscribed"], limit: 10 },
          },
        }),
      ),
  }));
  const rendered = createQuery(() => ({
    queryKey: tenantKey(
      "campaign-preview",
      props.campaign.id,
      props.campaign.updated_at,
      subscriber() || lang(),
    ),
    queryFn: () =>
      unwrap(
        api.POST("/admin/v1/campaigns/{id}/preview", {
          params: { header: tenantHeader(), path: { id: props.campaign.id } },
          body: subscriber() ? { subscriber_id: subscriber() } : { locale: lang() },
        }),
      ),
  }));
  return (
    <Card labelledBy="campaign-preview" title={t("marketing.preview")}>
      <div class="mb-3 grid gap-1">
        <Show when={locales().length > 1}>
          <SelectField
            hideLabel
            label={t("marketing.language")}
            value={lang()}
            options={locales().map((l) => ({ value: l, label: languageName(l) }))}
            disabled={subscriber() !== ""}
            onChange={setLocale}
          />
        </Show>
        <Collapse summary={t("marketing.previewOptions")}>
          <div class="grid gap-3 pb-2">
            <TextField
              type="search"
              label={t("marketing.findSubscriber")}
              value={q()}
              onChange={setQ}
            />
            <SelectField
              label={t("marketing.previewAs")}
              value={subscriber()}
              options={[
                { value: "", label: t("marketing.noSubscriber") },
                ...(found.data?.items ?? []).map((s) => ({ value: s.id, label: s.email })),
              ]}
              onChange={setSubscriber}
            />
          </div>
        </Collapse>
      </div>
      <QueryState query={rendered}>{(r) => <RenderedEmail email={r} />}</QueryState>
    </Card>
  );
}

const PREVIEW_PAUSE_MS = 500;

function PreviewPane(props: { asked: boolean; children: JSX.Element }) {
  const [displayed, setDisplayed] = createSignal(false);
  const watch = (el: HTMLElement) => {
    const observer = new ResizeObserver(
      ([entry]) => entry && setDisplayed(entry.contentRect.width > 0),
    );
    observer.observe(el);
    onCleanup(() => observer.disconnect());
  };
  createEffect(() => {
    if (props.asked && displayed()) requestAnimationFrame(() => showSection("campaign-preview"));
  });
  return (
    <div ref={watch} class="min-w-0" classList={{ "@max-5xl:hidden": !props.asked }}>
      <Show when={displayed()}>{props.children}</Show>
    </div>
  );
}

function DraftPreview(props: { content: Content; locale: string }) {
  const typed = createMemo(() => finishedContent(props.content[props.locale] ?? blankContent()));
  const now = () => ({ locale: props.locale, body: JSON.stringify(typed().content) });
  const [shown, setShown] = createSignal(now());
  createEffect(() => {
    const next = now();
    const pause = untrack(shown).locale === next.locale ? PREVIEW_PAUSE_MS : 0;
    const timer = setTimeout(() => setShown(next), pause);
    onCleanup(() => clearTimeout(timer));
  });
  const rendered = createQuery(() => {
    const { locale, body } = shown();
    return {
      queryKey: tenantKey("campaign-draft-preview", body, locale),
      queryFn: () =>
        unwrap(
          api.POST("/admin/v1/campaigns/preview", {
            params: { header: tenantHeader() },
            body: { locale, content: JSON.parse(body) },
          }),
        ),
      placeholderData: (
        previous: Schemas["RenderedEmail"] | undefined,
        of: { queryKey: readonly unknown[] } | undefined,
      ) => (of?.queryKey.at(-1) === locale ? previous : undefined),
    };
  });
  const missing = () =>
    typed()
      .missing.map((m) =>
        m === "subject"
          ? t("marketing.subject").toLocaleLowerCase()
          : t("marketing.missingBlock", { n: m.n, type: t(`marketing.block_${m.type}`) }),
      )
      .join(", ");
  return (
    <Card
      labelledBy="campaign-preview"
      title={t("marketing.preview")}
      description={t("marketing.previewTyped", { language: languageName(props.locale) })}
    >
      <Show when={missing()}>
        {(parts) => (
          <p role="status" class="mb-3 text-sm text-warning-700">
            {t("marketing.stillMissing", { parts: parts() })}
          </p>
        )}
      </Show>
      <Show
        when={shown().locale === props.locale}
        fallback={<LoadingState label={t("common.loading")} />}
      >
        <QueryState query={rendered}>{(email) => <RenderedEmail email={email} />}</QueryState>
      </Show>
    </Card>
  );
}

function RenderedEmail(props: { email: Schemas["RenderedEmail"] }) {
  return (
    <div class="flex flex-col gap-3">
      <p class="text-sm">
        <span class="text-muted-foreground">{t("marketing.subject")}: </span>
        <span class="font-semibold text-heading">{props.email.subject || "—"}</span>
      </p>
      <p class="text-sm text-muted-foreground">
        {t("marketing.previewMarket", { market: props.email.market })}{" "}
        <Show when={props.email.shop_locale}>
          {(code) => t("marketing.previewShopLocale", { language: languageName(code()) })}
        </Show>
      </p>
      <iframe
        title={t("marketing.previewFrame")}
        sandbox=""
        srcdoc={withBucketPictures(MEDIA_BASE, props.email.html)}
        class="h-[36rem] w-full rounded-md border border-border bg-white"
      />
      <Collapse summary={t("marketing.plainText")}>
        <pre class="max-h-96 overflow-auto rounded-md border border-border bg-subtle p-3 font-mono text-xs whitespace-pre-wrap">
          {props.email.text}
        </pre>
      </Collapse>
    </div>
  );
}

function Reach(props: { rules: Schemas["Rules"] | undefined; written: string[] }) {
  const audience = useAudience(
    () => props.rules ?? { match: "all", conditions: [] },
    () => props.rules !== undefined,
  );
  const named = (codes: [string, number][]) =>
    codes.map(([code, count]) => `${languageName(code)} (${count})`).join(", ");
  const missing = () =>
    Object.entries(audience.data?.by_locale ?? {}).filter(
      ([code]) => !props.written.includes(code),
    );
  /** As the sender does: without the person's and the market's language, the first by its code. */
  const last = () => props.written.toSorted()[0];
  return (
    <div role="status" class="grid gap-1 text-sm">
      <Show
        when={audience.data}
        fallback={
          <p class="text-muted-foreground">
            {audience.isError ? t("marketing.countFailed") : t("marketing.counting")}
          </p>
        }
      >
        {(data) => (
          <>
            <p>
              <strong class="font-semibold text-heading">
                {plural("marketing.matching", data().count)}
              </strong>
              <Show when={data().count > 0}>{`: ${named(Object.entries(data().by_locale))}`}</Show>
            </p>
            <Show when={missing().length > 0 && last()}>
              {(code) => (
                <p class="text-muted-foreground">
                  {t("marketing.withoutVersion", {
                    languages: named(missing()),
                    last: languageName(code()),
                  })}
                </p>
              )}
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}

export default function CampaignEditor() {
  const params = useParams();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const segments = useSegments();
  const markets = useMarkets();
  const detailKey = (id: string | undefined) => tenantKey("campaign", id);

  const campaign = createQuery(() => ({
    queryKey: detailKey(params.id),
    enabled: !!params.id,
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/campaigns/{id}", {
          params: { header: tenantHeader(), path: { id: params.id ?? "" } },
        }),
      ),
    refetchInterval: ({ state }) => (state.data && stillSending(state.data) ? 5000 : false),
  }));
  const plan = useShopPlan();
  const closing = createMemo(() => {
    const c = params.id ? campaign.data : undefined;
    if (c?.stopped_by_closing)
      return c.status === "cancelled"
        ? { title: t("marketing.closedCutShortTitle"), text: t("marketing.closedCutShort") }
        : { title: t("marketing.refusedTitle"), text: t("marketing.closedNotSent") };
    return c?.status === "scheduled" && plan.data?.shop.state === "closed"
      ? { title: t("marketing.closedWaitingTitle"), text: t("marketing.closedWaiting") }
      : undefined;
  });

  const [name, setName] = createSignal("");
  const [segmentId, setSegmentId] = createSignal("");
  const [content, setContent] = createSignal<Content>(fullContent());
  const [locale, setLocale] = createSignal("cs");
  const [problem, setProblem] = createSignal<ContentProblem | null>(null);
  const [error, setError] = createSignal<string>();
  const [loaded, setLoaded] = createSignal("");

  const setLocaleContent = (l: string, patch: Partial<LocaleContent>) =>
    setContent({ ...content(), [l]: { ...(content()[l] ?? blankContent()), ...patch } });

  const fill = (c: Campaign | null) => {
    setName(c?.name ?? "");
    setSegmentId(c?.segment_id ?? "");
    setContent(fullContent(c?.content));
    setProblem(null);
    setError(undefined);
  };
  createEffect(() => {
    const key = JSON.stringify(detailKey(params.id));
    if (loaded() === key) return;
    if (!params.id) {
      if (markets.isPending) return;
      const home = markets.data?.items.find((m) => m.is_default)?.default_locale.slice(0, 2);
      const first = CONTENT_LOCALES.find((l) => l === home) ?? "cs";
      fill(null);
      setLocaleContent(first, starterContent());
      setLocale(first);
      setLoaded(key);
    } else if (campaign.data) {
      fill(campaign.data);
      setLocale(Object.keys(campaign.data.content)[0] ?? "cs");
      setLoaded(key);
    }
  });

  const body = () => campaignInput(name(), segmentId(), content());
  const dirty = () => {
    const c = campaign.data;
    return (
      !c ||
      JSON.stringify(body()) !==
        JSON.stringify(campaignInput(c.name, c.segment_id ?? "", c.content))
    );
  };

  const onSaved = async (result: Campaign) => {
    qc.setQueryData(detailKey(result.id), result);
    await qc.invalidateQueries({ queryKey: tenantKey("campaigns") });
  };

  const create = submission();
  const save = createMutation(() => ({
    mutationFn: (input: Schemas["CampaignInput"]) =>
      params.id
        ? unwrap(
            api.PUT("/admin/v1/campaigns/{id}", {
              params: { header: tenantHeader(), path: { id: params.id } },
              body: input,
            }),
          )
        : unwrap(
            api.POST("/admin/v1/campaigns", {
              params: { header: create.header(input) },
              body: input,
            }),
          ),
    onSuccess: async (result) => {
      const created = !params.id;
      await onSaved(result);
      showToast({
        title: created ? t("common.created") : t("common.saved"),
        closeLabel: t("common.close"),
      });
      if (created) {
        create.done();
        navigate(`/marketing/campaigns/${result.id}`, { replace: true });
      } else {
        // Take over the server's normalized content (sanitized HTML, trimmed text).
        fill(result);
      }
    },
    onError: (err) => setError(errorMessage(err)),
  }));
  const submit = () => {
    setError(undefined);
    const p = contentProblem(content());
    setProblem(p);
    if (p && p.kind !== "no_content") setLocale(p.locale);
    if (!p) save.mutate(body());
  };

  // --- actions on a saved campaign ---------------------------------------------------------
  const [testing, setTesting] = createSignal(false);
  const [testTo, setTestTo] = createSignal("");
  const [testLocale, setTestLocale] = createSignal("");
  const [scheduling, setScheduling] = createSignal(false);
  const [when, setWhen] = createSignal<"now" | "later">("now");
  const [at, setAt] = createSignal("");
  const [cancelling, setCancelling] = createSignal(false);
  const [dialogError, setDialogError] = createSignal<unknown>();
  const id = () => params.id ?? "";
  const locales = () => Object.keys(campaign.data?.content ?? {});

  const sendTest = createMutation(() => ({
    mutationFn: (emails: string[]) =>
      unwrap(
        api.POST("/admin/v1/campaigns/{id}/test", {
          params: { header: tenantHeader(), path: { id: id() } },
          body: { emails, locale: testLocale() || null },
        }),
      ),
    onSuccess: (r) => {
      setTesting(false);
      showToast({
        title: t("marketing.testSent", { n: String(r.queued) }),
        closeLabel: t("common.close"),
      });
    },
    onError: (err) => setDialogError(() => err),
  }));

  const schedule = createMutation(() => ({
    mutationFn: (when: string | null) =>
      unwrap(
        api.POST("/admin/v1/campaigns/{id}/schedule", {
          params: { header: tenantHeader(), path: { id: id() } },
          body: { at: when },
        }),
      ),
    onSuccess: async (result) => {
      setScheduling(false);
      await onSaved(result);
      showToast({ title: t("marketing.scheduled"), closeLabel: t("common.close") });
    },
    onError: (err) => setDialogError(() => err),
  }));

  const cancel = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.POST("/admin/v1/campaigns/{id}/cancel", {
          params: { header: tenantHeader(), path: { id: id() } },
        }),
      ),
    onSuccess: async (result) => {
      setCancelling(false);
      await onSaved(result);
      showToast({ title: t("marketing.cancelled"), closeLabel: t("common.close") });
    },
    onError: (err) => {
      setCancelling(false);
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });
    },
  }));

  const audience = useAudience(
    () =>
      segments.data?.items.find((s) => s.id === campaign.data?.segment_id)?.rules ?? {
        match: "all",
        conditions: [],
      },
    () => scheduling() && segments.data !== undefined,
  );
  const countFailed = () => segments.isError || audience.isError;
  const counting = () => !countFailed() && (audience.isFetching || !audience.data);
  const segmentName = (sid: string | null | undefined) =>
    sid
      ? (segments.data?.items.find((s) => s.id === sid)?.name ?? "—")
      : t("marketing.allSubscribers");
  const [previewAsked, setPreviewAsked] = createSignal(false);
  const askForPreview = () => {
    setPreviewAsked(true);
    showSection("campaign-preview");
  };
  const isDraft = () => !params.id || campaign.data?.status === "draft";

  const unsaved = () => isDraft() && dirty();

  const editor = () => (
    <form
      class="flex min-w-0 flex-col gap-4"
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
    >
      <Card>
        <div class="grid gap-5 @2xl:grid-cols-2">
          <TextField
            label={t("marketing.name")}
            description={t("marketing.nameHint")}
            value={name()}
            onChange={setName}
            required
            maxLength={200}
          />
          <SelectField
            label={t("marketing.recipients")}
            value={segmentId()}
            options={[
              { value: "", label: t("marketing.allSubscribers") },
              ...(segments.data?.items ?? []).map((s) => ({ value: s.id, label: s.name })),
            ]}
            onChange={setSegmentId}
          />
        </div>
        <div class="mt-4">
          <Reach
            rules={
              segments.data
                ? (segments.data.items.find((x) => x.id === segmentId())?.rules ?? {})
                : undefined
            }
            written={Object.keys(body().content)}
          />
        </div>
      </Card>
      <Card title={t("marketing.contentTitle")} description={t("marketing.languagesHint")}>
        <Tabs
          label={t("marketing.languages")}
          value={locale()}
          onChange={setLocale}
          items={CONTENT_LOCALES.map((l) => ({
            value: l,
            label: languageName(l),
            content: () => (
              <div class="flex flex-col gap-5">
                <TextField
                  label={t("marketing.subject")}
                  value={content()[l]?.subject ?? ""}
                  maxLength={200}
                  onChange={(subject) => setLocaleContent(l, { subject })}
                />
                <TextField
                  label={t("marketing.preheader")}
                  description={t("marketing.preheaderHint")}
                  value={content()[l]?.preheader ?? ""}
                  maxLength={200}
                  onChange={(preheader) => setLocaleContent(l, { preheader })}
                />
                <EmailBlockEditor
                  blocks={content()[l]?.blocks ?? []}
                  invalid={(() => {
                    const p = problem();
                    return p?.kind === "block" && p.locale === l ? p.index : undefined;
                  })()}
                  onChange={(blocks) => setLocaleContent(l, { blocks })}
                />
              </div>
            ),
          }))}
        />
      </Card>
      <Show when={problem()}>{(p) => <Alert tone="error">{problemText(p())}</Alert>}</Show>
      <Show when={error()}>
        <Alert tone="error">{error()}</Alert>
      </Show>
      <div
        class="z-10 flex flex-wrap items-center gap-x-4 gap-y-2 border-t border-border bg-ground py-3"
        classList={{ "sticky bottom-(--bottom-bar)": unsaved() }}
      >
        <Button
          type="submit"
          variant={unsaved() ? "confirm" : "default"}
          loading={save.isPending}
          disabled={!unsaved()}
        >
          {t("marketing.saveDraft")}
        </Button>
        <Button class="@5xl:hidden" onClick={askForPreview}>
          {t("marketing.preview")}
        </Button>
        <Show when={params.id && unsaved()}>
          <p class="text-sm text-muted-foreground">{t("marketing.unsavedHint")}</p>
        </Show>
      </div>
    </form>
  );

  const summary = (c: Campaign) => {
    const undelivered = () => PROBLEMS.reduce((sum, k) => sum + c.stats[k], 0);
    return (
      <div class="flex min-w-0 flex-col gap-4">
        <Show when={c.stats.recipients > 0}>
          <Card labelledBy="campaign-stats" title={t("marketing.stats")}>
            <dl class="grid grid-cols-2 gap-x-6 gap-y-4 @2xl:grid-cols-3">
              <For each={RESULTS}>
                {(k) => (
                  <div class="flex min-w-0 flex-col gap-0.5">
                    <dt class="text-sm text-muted-foreground">
                      {t(k === "clicked" ? "marketing.clickers" : `marketing.stat_${k}`)}
                    </dt>
                    <Show
                      when={k === "sent" || resultsKnown(c.stats)}
                      fallback={
                        <dd class="text-sm text-muted-foreground">
                          {t("marketing.waitingResults")}
                        </dd>
                      }
                    >
                      <dd class="figures text-2xl font-semibold text-heading">
                        {k === "sent" ? c.stats.accepted : c.stats[k]}
                        <Show
                          when={
                            k === "sent"
                              ? stillSending(c) &&
                                t("marketing.handedOverOf", { sent: c.stats.sent })
                              : share(c.stats[k], c.stats.accepted)
                          }
                        >
                          {(text) => (
                            <span class="ml-2 text-sm font-normal text-muted-foreground">
                              {text()}
                            </span>
                          )}
                        </Show>
                      </dd>
                    </Show>
                  </div>
                )}
              </For>
            </dl>
            <Show when={undelivered() > 0}>
              <Collapse
                class="mt-4 border-t border-border pt-2"
                summary={t("marketing.problems", { n: undelivered() })}
              >
                <dl class="figures grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1 text-sm">
                  <For each={PROBLEMS.filter((k) => c.stats[k] > 0)}>
                    {(k) => (
                      <>
                        <dt class="text-muted-foreground">{t(`marketing.stat_${k}`)}</dt>
                        <dd>{c.stats[k]}</dd>
                      </>
                    )}
                  </For>
                </dl>
              </Collapse>
            </Show>
          </Card>
        </Show>
        <Card title={t("marketing.basics")}>
          <dl class="grid grid-cols-[auto_minmax(0,1fr)] gap-x-6 gap-y-2 text-sm [&_dt]:text-muted-foreground">
            <dt>{t("marketing.recipients")}</dt>
            <dd>{segmentName(c.segment_id)}</dd>
            <For each={campaignTimes(c)}>
              {(time) => (
                <>
                  <dt>{t(`marketing.${time.label}`)}</dt>
                  <dd class="figures">{formatDateTime(time.at)}</dd>
                </>
              )}
            </For>
            <Show when={c.status !== "scheduled"}>
              <dt>{t("marketing.stat_recipients")}</dt>
              <dd class="figures">{c.stats.recipients}</dd>
              <dt>{t("marketing.stat_clicks")}</dt>
              <dd class="figures">{c.stats.clicks}</dd>
            </Show>
            <For each={Object.entries(c.content)}>
              {([l, lc]) => (
                <>
                  <dt>
                    {t("marketing.subject")} ({languageName(l)})
                  </dt>
                  <dd class="break-words">{lc.subject}</dd>
                </>
              )}
            </For>
          </dl>
        </Card>
      </div>
    );
  };

  const openSending = () => {
    setDialogError(undefined);
    setWhen("now");
    setAt("");
    setScheduling(true);
  };
  const actions = () => (
    <Show when={campaign.data}>
      {(c) => (
        <>
          <Show when={!isDraft()}>
            <Button class="@5xl:hidden" onClick={askForPreview}>
              {t("marketing.preview")}
            </Button>
          </Show>
          <Button
            disabled={unsaved()}
            onClick={() => {
              setDialogError(undefined);
              setTestLocale("");
              setTesting(true);
            }}
          >
            {t("marketing.sendTest")}
          </Button>
          <Show when={c().status === "scheduled" || c().status === "sending"}>
            <Button variant="danger" category="secondary" onClick={() => setCancelling(true)}>
              {t("marketing.cancelSending")}
            </Button>
          </Show>
          <Show when={c().status === "scheduled"}>
            <Button onClick={openSending}>{t("marketing.reschedule")}</Button>
          </Show>
          <Show when={c().status === "draft"}>
            <Button
              variant={unsaved() ? "default" : "confirm"}
              disabled={unsaved()}
              onClick={openSending}
            >
              {t("marketing.schedule")}
            </Button>
          </Show>
        </>
      )}
    </Show>
  );
  const beside = "grid items-start gap-4 @5xl:grid-cols-[minmax(0,1fr)_minmax(0,24rem)]";

  return (
    <>
      <PageHeader
        title={
          params.id ? (campaign.data?.name ?? t("marketing.campaign")) : t("marketing.newCampaign")
        }
        description={
          <Show when={params.id ? campaign.data : undefined}>
            {(c) => (
              <Badge tone={campaignTone[c().status]}>{t(`marketing.cstatus_${c().status}`)}</Badge>
            )}
          </Show>
        }
        back={{ href: "/marketing/campaigns", label: t("marketing.campaigns") }}
        actions={params.id ? actions() : undefined}
      />
      <Show when={params.id ? campaign.data?.refused : undefined}>
        {(r) => (
          <Alert tone="turn" class="mb-4" title={t("marketing.refusedTitle")}>
            {t("marketing.refusedText", {
              needs: formatNumber(r().needs, adminLocale()),
              left: formatNumber(r().left, adminLocale()),
            })}{" "}
            <ToPlans />
          </Alert>
        )}
      </Show>
      <Show when={closing()}>
        {(said) => (
          <Alert tone="turn" class="mb-4" title={said().title}>
            {said().text} <ToPlans />
          </Alert>
        )}
      </Show>
      <Switch>
        <Match when={!params.id}>
          <Show when={loaded()} fallback={<LoadingState label={t("common.loading")} />}>
            <div class={beside}>
              {editor()}
              <PreviewPane asked={previewAsked()}>
                <DraftPreview content={content()} locale={locale()} />
              </PreviewPane>
            </div>
          </Show>
        </Match>
        <Match when={true}>
          <QueryState query={campaign}>
            {(c) => (
              <div class={beside}>
                <Show when={c.status === "draft"} fallback={summary(c)}>
                  {editor()}
                </Show>
                <PreviewPane asked={previewAsked()}>
                  <Show when={unsaved()} fallback={<CampaignPreview campaign={c} />}>
                    <DraftPreview content={content()} locale={locale()} />
                  </Show>
                </PreviewPane>
              </div>
            )}
          </QueryState>
        </Match>
      </Switch>

      <Dialog
        open={testing()}
        onOpenChange={setTesting}
        title={t("marketing.sendTest")}
        description={t("marketing.sendTestDesc")}
      >
        <form
          class="flex flex-col gap-3"
          onSubmit={(e) => {
            e.preventDefault();
            const emails = parseEmails(testTo());
            if (!emails) {
              setDialogError(t("marketing.testEmailsHint"));
              return;
            }
            setDialogError(undefined);
            sendTest.mutate(emails);
          }}
        >
          <TextField
            label={t("marketing.testEmails")}
            description={t("marketing.testEmailsHint")}
            multiline
            rows={3}
            value={testTo()}
            onChange={setTestTo}
            required
          />
          <SelectField
            label={t("marketing.language")}
            value={testLocale()}
            options={[
              { value: "", label: t("marketing.defaultLanguage") },
              ...locales().map((l) => ({ value: l, label: languageName(l) })),
            ]}
            onChange={setTestLocale}
          />
          <Show when={dialogError()}>
            <Alert tone="error">
              <ErrorText error={dialogError()} />
            </Alert>
          </Show>
          <div class="flex justify-end gap-2">
            <Button onClick={() => setTesting(false)}>{t("common.cancel")}</Button>
            <Button type="submit" variant="confirm" loading={sendTest.isPending}>
              {t("marketing.send")}
            </Button>
          </div>
        </form>
      </Dialog>

      <Dialog
        open={scheduling()}
        onOpenChange={setScheduling}
        title={t("marketing.scheduleTitle")}
        description={t("marketing.scheduleDesc", {
          segment: segmentName(campaign.data?.segment_id),
        })}
      >
        <form
          class="flex flex-col gap-3"
          onSubmit={(e) => {
            e.preventDefault();
            if (when() === "now") {
              schedule.mutate(null);
              return;
            }
            const iso = fromLocalInput(at());
            if (!iso) {
              setDialogError(t("marketing.pickTime"));
              return;
            }
            schedule.mutate(iso);
          }}
        >
          <SelectField
            label={t("marketing.when")}
            value={when()}
            options={[
              { value: "now", label: t("marketing.sendNow") },
              { value: "later", label: t("marketing.sendLater") },
            ]}
            onChange={(v) => setWhen(v === "later" ? "later" : "now")}
          />
          <Switch fallback={<LoadingState label={t("common.loading")} />}>
            <Match when={countFailed()}>
              <Alert tone="warning">{t("marketing.countFailed")}</Alert>
            </Match>
            <Match when={!counting() && audience.data}>
              {(data) => (
                <Alert tone={data().count > 0 ? "info" : "warning"}>
                  {plural("marketing.audience", data().count)}
                </Alert>
              )}
            </Match>
          </Switch>
          <Show when={when() === "later"}>
            <DateTimeField label={t("marketing.sendAt")} value={at()} onChange={setAt} />
          </Show>
          <Show when={dialogError()}>
            <Alert tone="error">
              <ErrorText error={dialogError()} />
            </Alert>
          </Show>
          <div class="flex justify-end gap-2">
            <Button onClick={() => setScheduling(false)}>{t("common.cancel")}</Button>
            <Button
              type="submit"
              variant="confirm"
              loading={schedule.isPending}
              disabled={counting()}
            >
              {when() === "now" ? t("marketing.sendNow") : t("marketing.scheduleSet")}
            </Button>
          </div>
        </form>
      </Dialog>

      <ConfirmDialog
        open={cancelling()}
        onOpenChange={setCancelling}
        title={t("marketing.cancelTitle")}
        description={t("marketing.cancelDesc")}
        confirmLabel={t("marketing.cancelSending")}
        cancelLabel={t("common.close")}
        danger
        pending={cancel.isPending}
        onConfirm={() => cancel.mutate()}
      />
    </>
  );
}
