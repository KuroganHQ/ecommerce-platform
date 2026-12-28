/** AI settings: this month's usage against the allowance, and the translation glossary. */
import {
  Alert,
  Button,
  Card,
  Collapse,
  ProgressBar,
  showToast,
  TextField,
  Toggle,
} from "@platform/ui";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, For, Index, Show } from "solid-js";
import { Jumps } from "../components/Jumps.tsx";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { errorMessage, formatDate, languageName, locale, plural, t } from "../i18n/index.ts";
import { requestsLeft, useAiUsage } from "../lib/ai.ts";
import { formatNumber } from "../lib/analytics.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { CONTENT_LOCALES } from "../lib/product-form.ts";

type Entry = { term: string; translations: Record<string, string> };

const FEATURES = [
  "product_description",
  "category_description",
  "seo",
  "translate",
  "bulk_plan",
  "review_summary",
  "alt_text",
  "insight_hypothesis",
  "assistant_chat",
  "theme_edit",
  "theme_wish",
  "shop_start",
] as const;

function featureLabel(f: string): string {
  const known = FEATURES.find((x) => x === f);
  return known ? t(`ai.feature_${known}`) : f;
}

const percent = (share: number) =>
  new Intl.NumberFormat(locale(), { style: "percent", maximumFractionDigits: 0 }).format(share);

function usd(micros: number): string {
  return `$${(micros / 1_000_000).toFixed(2)}`;
}

function Usage(props: { u: Schemas["UsageSummary"] }) {
  const number = (n: number) => formatNumber(n, locale());
  const share = () =>
    props.u.tokens_quota > 0 ? Math.min(1, props.u.tokens_used / props.u.tokens_quota) : 1;
  const calls = () => props.u.by_feature.reduce((n, f) => n + f.calls, 0);
  const left = () => requestsLeft(props.u);
  const renews = () => {
    const month = new Date(props.u.month_start);
    return formatDate(
      new Date(Date.UTC(month.getUTCFullYear(), month.getUTCMonth() + 1, 1, 12)).toISOString(),
    );
  };
  const wide = "hidden @2xl:table-cell";
  return (
    <Card labelledBy="ai-usage-h" class="max-w-3xl" title={t("ai.usage")}>
      <div class="flex flex-col gap-4">
        <Show
          when={props.u.provider !== "disabled"}
          fallback={<Alert tone="info">{t("ai.notAvailable")}</Alert>}
        >
          <Show when={share() < 1} fallback={<Alert tone="error">{t("ai.quotaExceeded")}</Alert>}>
            <div>
              <p class="figures text-xl font-semibold text-heading">
                {left() === undefined
                  ? t("ai.nothingUsed")
                  : plural("ai.requestsLeft", left() ?? 0)}
              </p>
              <p class="text-sm text-muted-foreground">
                {left() === undefined
                  ? t("ai.renews", { date: renews() })
                  : `${t("ai.estimate")} ${t("ai.renews", { date: renews() })}`}
              </p>
            </div>
          </Show>
          <div class="flex max-w-md flex-col gap-2">
            <ProgressBar
              label={t("ai.usage")}
              max={1}
              value={share()}
              tone={share() >= 0.95 ? "error" : share() >= 0.8 ? "warning" : "neutral"}
            />
            <p class="figures text-sm text-muted-foreground" classList={{ hidden: calls() === 0 }}>
              {t("ai.shareUsed", { share: percent(share()), requests: number(calls()) })}
            </p>
          </div>
        </Show>
        <Show when={props.u.by_feature.length > 0}>
          <Collapse summary={t("ai.showDetails")}>
            <div class="flex flex-col gap-4">
              <table class={tableClass} aria-label={t("ai.byFeature")}>
                <thead>
                  <tr>
                    <Th>{t("ai.feature")}</Th>
                    <Th class="text-right">{t("ai.calls")}</Th>
                    <Th class={`text-right ${wide}`}>{t("ai.tokensCol")}</Th>
                    <Th class={`text-right ${wide}`}>{t("ai.cost")}</Th>
                  </tr>
                </thead>
                <tbody>
                  <For each={props.u.by_feature}>
                    {(f) => (
                      <tr>
                        <td class={tdClass}>{featureLabel(f.feature)}</td>
                        <td class={`${tdClass} figures text-right`}>{number(f.calls)}</td>
                        <td class={`${tdClass} figures text-right ${wide}`}>{number(f.tokens)}</td>
                        <td class={`${tdClass} figures text-right ${wide}`}>
                          {usd(f.cost_micros)}
                        </td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
              <dl class="grid grid-cols-[max-content_1fr] gap-x-6 gap-y-2 text-sm [&_dt]:text-muted-foreground">
                <dt>{t("ai.tokensCol")}</dt>
                <dd class="figures">
                  {props.u.provider === "disabled"
                    ? number(props.u.tokens_used)
                    : t("ai.tokens", {
                        used: number(props.u.tokens_used),
                        quota: number(props.u.tokens_quota),
                      })}
                </dd>
                <dt>{t("ai.cost")}</dt>
                <dd class="figures">{usd(props.u.cost_micros)}</dd>
                <Show when={props.u.provider !== "disabled"}>
                  <dt>{t("ai.model")}</dt>
                  <dd class="font-mono text-xs break-all">
                    {props.u.provider === "fake" ? t("ai.demo") : props.u.model}
                  </dd>
                </Show>
              </dl>
            </div>
          </Collapse>
        </Show>
      </div>
    </Card>
  );
}

function GlossaryEditor() {
  const query = createQuery(() => ({
    queryKey: tenantKey("ai-glossary"),
    queryFn: () => unwrap(api.GET("/admin/v1/ai/glossary", { params: { header: tenantHeader() } })),
  }));
  const [entries, setEntries] = createSignal<Entry[]>([]),
    [loaded, setLoaded] = createSignal(""),
    [error, setError] = createSignal<string>();
  createEffect(() => {
    const key = JSON.stringify(tenantKey("ai-glossary"));
    if (query.data && loaded() !== key) {
      setEntries(
        query.data.entries.map((e) => ({ term: e.term, translations: { ...e.translations } })),
      );
      setLoaded(key);
    }
  });
  const set = (i: number, patch: Partial<Entry>) =>
    setEntries(entries().map((e, j) => (i === j ? { ...e, ...patch } : e)));
  const save = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.PUT("/admin/v1/ai/glossary", {
          params: { header: tenantHeader() },
          body: {
            entries: entries()
              .filter((e) => e.term.trim())
              .map((e) => ({
                term: e.term.trim(),
                translations: Object.fromEntries(
                  Object.entries(e.translations)
                    .map(([l, v]) => [l, v.trim()])
                    .filter(([, v]) => v),
                ),
              })),
          },
        }),
      ),
    onMutate: () => setError(undefined),
    onSuccess: (g) => {
      setEntries(g.entries.map((e) => ({ term: e.term, translations: { ...e.translations } })));
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
    },
    onError: (e: unknown) => setError(errorMessage(e)),
  }));
  return (
    <Card
      labelledBy="ai-glossary-h"
      class="max-w-5xl"
      title={t("ai.glossary")}
      description={t("ai.glossaryDesc")}
    >
      <QueryState query={query}>
        {() => (
          <form
            class="flex flex-col gap-4"
            onSubmit={(e) => {
              e.preventDefault();
              save.mutate();
            }}
          >
            <Show
              when={entries().length > 0}
              fallback={
                <p class="rounded-md border border-dashed border-border p-4 text-center text-sm text-muted-foreground">
                  {t("ai.glossaryEmpty")}
                </p>
              }
            >
              <ul class="flex flex-col gap-2" aria-label={t("ai.glossary")}>
                <Index each={entries()}>
                  {(e, i) => (
                    <li class="grid items-end gap-2 border-b border-border pb-3 sm:grid-cols-[2fr_1fr_1fr_1fr_auto]">
                      <TextField
                        label={t("ai.term", { n: i + 1 })}
                        value={e().term}
                        maxLength={100}
                        onChange={(term) => set(i, { term })}
                      />
                      <For each={CONTENT_LOCALES}>
                        {(l) => (
                          <TextField
                            label={t("ai.fixed", { language: languageName(l), n: i + 1 })}
                            value={e().translations[l] ?? ""}
                            maxLength={100}
                            placeholder={
                              e().term ? t("ai.fixedBlank", { term: e().term }) : undefined
                            }
                            onChange={(v) =>
                              set(i, { translations: { ...e().translations, [l]: v } })
                            }
                          />
                        )}
                      </For>
                      <Button
                        category="tertiary"
                        icon="remove"
                        onClick={() => setEntries(entries().filter((_, j) => j !== i))}
                        aria-label={t("ai.removeTerm", { term: e().term || String(i + 1) })}
                      >
                        {t("common.remove")}
                      </Button>
                    </li>
                  )}
                </Index>
              </ul>
            </Show>
            <Show when={error()}>
              <Alert tone="error">{error()}</Alert>
            </Show>
            <div>
              <Button
                icon="plus"
                onClick={() => setEntries([...entries(), { term: "", translations: {} }])}
              >
                {t("ai.addTerm")}
              </Button>
            </div>
            <div class="border-t border-border pt-4">
              <Button type="submit" variant="confirm" loading={save.isPending}>
                {t("common.save")}
              </Button>
            </div>
          </form>
        )}
      </QueryState>
    </Card>
  );
}

function ShopFeatures(props: { provider: string | undefined }) {
  const { can } = useMembership();
  const qc = useQueryClient();
  const available = () => props.provider !== "disabled";
  const key = () => tenantKey("ai-settings");
  const query = createQuery(() => ({
    queryKey: key(),
    queryFn: () => unwrap(api.GET("/admin/v1/ai/settings", { params: { header: tenantHeader() } })),
  }));
  const [error, setError] = createSignal<string>();
  const save = createMutation(() => ({
    mutationFn: (body: Schemas["AiSettingsChange"]) =>
      unwrap(api.PUT("/admin/v1/ai/settings", { params: { header: tenantHeader() }, body })),
    onMutate: () => setError(undefined),
    onSuccess: (saved) => {
      qc.setQueryData(key(), saved);
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
    },
    onError: (e: unknown) => setError(errorMessage(e)),
  }));
  const backfill = createMutation(() => ({
    mutationFn: () =>
      unwrap(api.POST("/admin/v1/ai/alt-texts/backfill", { params: { header: tenantHeader() } })),
    onMutate: () => setError(undefined),
    onSuccess: (r) =>
      showToast({ title: t("ai.altTextsQueued", { n: r.queued }), closeLabel: t("common.close") }),
    onError: (e: unknown) => setError(errorMessage(e)),
  }));
  const shown = (s: Schemas["AiSettings"], key: keyof Schemas["AiSettings"]) =>
    (save.isPending ? save.variables?.[key] : undefined) ?? s[key];
  return (
    <Card
      labelledBy="ai-shop-h"
      class="max-w-3xl"
      title={t("ai.shopFeatures")}
      description={
        available()
          ? t(props.provider === "fake" ? "ai.shopFeaturesDemo" : "ai.shopFeaturesDesc")
          : undefined
      }
    >
      <QueryState query={query}>
        {(s) => (
          <div class="flex flex-col gap-4">
            <Show when={!can("admin")}>
              <Alert tone="info">{t("ai.adminOnly")}</Alert>
            </Show>
            <Toggle
              label={t("ai.reviewSummaries")}
              description={t("ai.reviewSummariesDesc")}
              checked={shown(s, "review_summaries")}
              disabled={!can("admin") || save.isPending}
              onChange={(review_summaries) => save.mutate({ review_summaries })}
            />
            <Toggle
              label={t("ai.altTexts")}
              description={t("ai.altTextsDesc")}
              checked={shown(s, "alt_texts")}
              disabled={!can("admin") || save.isPending}
              onChange={(alt_texts) => save.mutate({ alt_texts })}
            />
            <Show when={available() && can("admin") && shown(s, "alt_texts")}>
              <div class="-mt-2 flex flex-col items-start gap-1 pl-13">
                <Button
                  disabled={save.isPending}
                  loading={backfill.isPending}
                  onClick={() => backfill.mutate()}
                >
                  {t("ai.altTextsBackfill")}
                </Button>
                <p class="text-sm text-muted-foreground">{t("ai.altTextsBackfillDesc")}</p>
              </div>
            </Show>
            <Toggle
              label={t("ai.insights")}
              description={t("ai.insightsDesc")}
              checked={shown(s, "insights")}
              disabled={!can("admin") || save.isPending}
              onChange={(insights) => save.mutate({ insights })}
            />
            <Show when={error()}>
              <Alert tone="error">{error()}</Alert>
            </Show>
          </div>
        )}
      </QueryState>
    </Card>
  );
}

export default function AiSettings() {
  const usage = useAiUsage();
  return (
    <>
      <PageHeader title={t("nav.aiUsage")} description={t("ai.settingsDesc")} />
      <Jumps
        label={t("content.parts")}
        to={[
          { headingId: "ai-usage-h", label: t("ai.usage") },
          { headingId: "ai-shop-h", label: t("ai.shopFeatures") },
          { headingId: "ai-glossary-h", label: t("ai.glossary") },
        ]}
      />
      <div class="flex flex-col gap-6">
        <Show when={usage.data?.provider === "fake"}>
          <Alert tone="warning" title={t("ai.demoTitle")} class="max-w-3xl">
            <p>
              {t("ai.demoHint")} {t("ai.demoReach")}
            </p>
            <p class="mt-2">{t("ai.demoSwitchOn")}</p>
            <Collapse
              class="mt-1"
              summary={<span class="font-normal">{t("ai.demoForServer")}</span>}
            >
              <p>{t("ai.demoServerKey")}</p>
            </Collapse>
          </Alert>
        </Show>
        <QueryState query={usage}>{(u) => <Usage u={u} />}</QueryState>
        <ShopFeatures provider={usage.data?.provider} />
        <GlossaryEditor />
      </div>
    </>
  );
}
