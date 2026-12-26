import {
  Alert,
  Button,
  Card,
  Checkbox,
  FieldGroup,
  linkClass,
  SelectField,
  showToast,
  TextField,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { ExplainResult } from "../components/ExplainResult.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { ProductPicker } from "../components/ProductPicker.tsx";
import { SaveBar } from "../components/SaveBar.tsx";
import { contentLocales, errorMessage, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { categoryOptions, useCategoryTree, useCollections, useMarkets } from "../lib/queries.ts";

type Settings = Schemas["RecommendationSettings"];
type Toggle = "bestsellers" | "bought_together" | "seasonal" | "recently_viewed" | "personalized";
const TOGGLES: Toggle[] = [
  "bought_together",
  "bestsellers",
  "seasonal",
  "personalized",
  "recently_viewed",
];

type Context = "home" | "product" | "category" | "cart" | "collection";

async function customerByEmail(email: string): Promise<string | undefined> {
  const found = await unwrap(
    api.GET("/admin/v1/customers", {
      params: { header: tenantHeader(), query: { q: email, limit: 20 } },
    }),
  );
  return found.items.find((c) => c.email.toLowerCase() === email.toLowerCase())?.id;
}

export default function Recommendations() {
  const qc = useQueryClient();
  const { can } = useMembership();
  const markets = useMarkets();
  const categories = useCategoryTree();

  const settings = createQuery(() => ({
    queryKey: tenantKey("recommendation-settings"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/recommendations/settings", { params: { header: tenantHeader() } })),
  }));
  const [edits, setEdits] = createSignal<Partial<Settings>>({});
  const form = () => settings.data && { ...settings.data, ...edits() };
  const set = (patch: Partial<Settings>) => setEdits((e) => ({ ...e, ...patch }));
  const save = createMutation(() => ({
    mutationFn: async ({ body }: { body: Settings; sent: Partial<Settings> }) => {
      const key = tenantKey("recommendation-settings");
      const saved = await unwrap(
        api.PUT("/admin/v1/recommendations/settings", {
          params: { header: tenantHeader() },
          body,
        }),
      );
      return { key, saved };
    },
    onSuccess: async ({ key, saved }, { sent }) => {
      qc.setQueryData<Settings>(key, saved);
      if (edits() === sent) setEdits({});
      await qc.invalidateQueries({ queryKey: tenantKey("recommendation-explain") });
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
    },
    onError: (err) =>
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") }),
  }));

  const unsaved = () =>
    TOGGLES.some((k) => form()?.[k] !== settings.data?.[k]) ||
    String(form()?.excluded_product_ids) !== String(settings.data?.excluded_product_ids);

  const fillText = (f: Settings) => {
    const by = f.bestsellers ? "Bestsellers" : "Newest";
    const lastYear = !f.bestsellers && f.seasonal ? ` ${t("recommendations.fillLastYear")}` : "";
    return t(`recommendations.${unsaved() ? "later" : "now"}${by}`) + lastYear;
  };

  // --- why recommended -----------------------------------------------------------------------
  const [market, setMarket] = createSignal<string>();
  const [context, setContext] = createSignal<Context>("home");
  const [products, setProducts] = createSignal<string[]>([]);
  const [category, setCategory] = createSignal<string>("");
  const [collection, setCollection] = createSignal<string>("");
  const [customer, setCustomer] = createSignal("");
  const [asked, setAsked] = createSignal<Record<string, string | number> | null>(null);
  const collections = useCollections();
  const anyProduct = createQuery(() => ({
    queryKey: tenantKey("any-product"),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/products", { params: { header: tenantHeader(), query: { limit: 1 } } }),
      ),
  }));
  const marketId = () => market() ?? markets.data?.items[0]?.id ?? "";
  const contextValue = (): string | null => {
    switch (context()) {
      case "home":
        return "home";
      case "cart":
        return products().length ? "cart" : null;
      case "product":
        return products()[0] ? `product:${products()[0]}` : null;
      case "category":
        return category() ? `category:${category()}` : null;
      case "collection":
        return collection() ? `collection:${collection()}` : null;
    }
  };
  const explain = createQuery(() => {
    const q = asked();
    return {
      queryKey: tenantKey("recommendation-explain", q),
      enabled: q !== null,
      queryFn: () =>
        unwrap(
          api.GET("/admin/v1/recommendations/explain", {
            params: {
              header: tenantHeader(),
              query: {
                market_id: String(q?.market_id ?? ""),
                context: String(q?.context ?? "home"),
                limit: 8,
                ids: q?.ids ? String(q.ids) : undefined,
                customer_id: q?.customer_id ? String(q.customer_id) : undefined,
              },
            },
          }),
        ),
    };
  });
  const ask = createMutation(() => ({
    mutationFn: async () => {
      const email = customer().trim();
      const customer_id = email ? await customerByEmail(email) : undefined;
      if (email && !customer_id) throw new Error("unknown customer");
      return {
        market_id: marketId(),
        context: contextValue() ?? "home",
        ...(context() === "cart" ? { ids: products().join(",") } : {}),
        ...(customer_id ? { customer_id } : {}),
      };
    },
    onSuccess: (q) => setAsked(q),
  }));
  const customerProblem = () => {
    if (!ask.error) return undefined;
    return ask.error instanceof ApiError
      ? errorMessage(ask.error)
      : t("recommendations.customerUnknown");
  };

  return (
    <>
      <PageHeader
        title={t("recommendations.title")}
        description={t("recommendations.description")}
      />
      <Show when={anyProduct.data?.items.length === 0}>
        <Alert tone="info" class="mb-6 max-w-2xl">
          {t("recommendations.noProducts")}{" "}
          <A href="/products" class={linkClass}>
            {t("recommendations.toProducts")}
          </A>
        </Alert>
      </Show>
      <Show when={settings.data} fallback={<QueryState query={settings}>{() => null}</QueryState>}>
        <Show when={form()}>
          {(f) => (
            <form
              class="flex max-w-2xl flex-col gap-6"
              onSubmit={(e) => {
                e.preventDefault();
                save.mutate({ body: f(), sent: edits() });
              }}
            >
              <Show when={!can("admin")}>
                <Alert tone="info">{t("recommendations.adminOnly")}</Alert>
              </Show>
              <Card aria-label={t("recommendations.title")}>
                <div class="flex flex-col gap-6">
                  <FieldGroup legend={t("recommendations.strategies")} description={fillText(f())}>
                    <For each={TOGGLES}>
                      {(k) => (
                        <Checkbox
                          label={t(`recommendations.strategy_${k}`)}
                          description={t(`recommendations.hint_${k}`)}
                          checked={f()[k]}
                          disabled={!can("admin")}
                          onChange={(on) => set({ [k]: on })}
                        />
                      )}
                    </For>
                  </FieldGroup>
                  <FieldGroup
                    legend={t("recommendations.excluded")}
                    description={t("recommendations.excludedHint")}
                  >
                    <Show
                      when={can("admin")}
                      fallback={
                        <p class="text-sm text-muted-foreground">
                          {t("collections.nSelected", {
                            n: String(f().excluded_product_ids?.length ?? 0),
                          })}
                        </p>
                      }
                    >
                      <Show when={`saved: ${settings.data?.excluded_product_ids}`} keyed>
                        <ProductPicker
                          value={f().excluded_product_ids ?? []}
                          onChange={(excluded_product_ids) => set({ excluded_product_ids })}
                        />
                      </Show>
                    </Show>
                  </FieldGroup>
                </div>
              </Card>
              <Show when={can("admin")}>
                <SaveBar>
                  <Button type="submit" variant="confirm" loading={save.isPending}>
                    {t("common.save")}
                  </Button>
                </SaveBar>
              </Show>
            </form>
          )}
        </Show>
      </Show>

      <Card
        labelledBy="why"
        class="mt-8 max-w-2xl"
        title={t("recommendations.whyTitle")}
        description={t("recommendations.whyDesc")}
      >
        <div class="flex flex-col gap-5">
          <form
            class="flex flex-col gap-4"
            onSubmit={(e) => {
              e.preventDefault();
              if (contextValue() && marketId()) ask.mutate();
            }}
          >
            <div class="grid gap-4 sm:grid-cols-2">
              <SelectField
                label={t("recommendations.market")}
                value={marketId()}
                options={(markets.data?.items ?? []).map((m) => ({ value: m.id, label: m.name }))}
                onChange={setMarket}
              />
              <SelectField
                label={t("recommendations.context")}
                value={context()}
                options={(["home", "product", "category", "cart", "collection"] as const).map(
                  (c) => ({ value: c, label: t(`recommendations.context_${c}`) }),
                )}
                onChange={(v) => setContext(v as Context)}
              />
            </div>
            <Show when={context() === "product" || context() === "cart"}>
              <ProductPicker value={products()} onChange={setProducts} />
            </Show>
            <Show when={context() === "category"}>
              <SelectField
                label={t("recommendations.category")}
                value={category()}
                options={[
                  { value: "", label: "—" },
                  ...categoryOptions(categories.data?.items ?? [], contentLocales()),
                ]}
                onChange={setCategory}
              />
            </Show>
            <Show when={context() === "collection"}>
              <SelectField
                label={t("recommendations.collection")}
                value={collection()}
                options={[
                  { value: "", label: "—" },
                  ...(collections.data?.items ?? []).map((c) => ({ value: c.id, label: c.name })),
                ]}
                onChange={setCollection}
              />
            </Show>
            <TextField
              label={t("recommendations.customer")}
              description={t("recommendations.customerHint")}
              value={customer()}
              onChange={(v) => {
                ask.reset();
                setCustomer(v);
              }}
              error={customerProblem()}
            />
            <div class="flex flex-wrap items-center gap-x-3 gap-y-2">
              <Button
                type="submit"
                disabled={contextValue() === null}
                loading={ask.isPending || explain.isFetching}
              >
                {t("recommendations.explain")}
              </Button>
              <p role="status" class="text-sm text-muted-foreground">
                {t("recommendations.usesSaved")}
                <Show when={unsaved()}> {t("recommendations.saveFirst")}</Show>
              </p>
            </div>
          </form>
          <Show when={asked()}>
            <div class="border-t border-border pt-5">
              <QueryState query={explain}>{(data) => <ExplainResult data={data} />}</QueryState>
            </div>
          </Show>
        </div>
      </Card>
    </>
  );
}
