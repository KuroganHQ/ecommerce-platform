import {
  Alert,
  Badge,
  Button,
  buttonClass,
  Card,
  Checkbox,
  Collapse,
  ConfirmDialog,
  ErrorState,
  FieldGroup,
  Icon,
  Menu,
  SelectField,
  showToast,
  Tabs,
  TextField,
} from "@platform/ui";
import { useNavigate, useParams } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, For, type JSX, onCleanup, Show } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import { AiMarks } from "../components/AiMarks.tsx";
import { AssistantLink } from "../components/AssistantLink.tsx";
import { MediaManager } from "../components/MediaManager.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { ParameterValues, parameterName } from "../components/ParameterValues.tsx";
import {
  priceFieldId,
  priceHistoryQuery,
  priceListLabel,
  ProductPrices,
  useProductStock,
} from "../components/ProductPrices.tsx";
import { RichText } from "../components/RichText.tsx";
import { createStockEdit } from "../components/StockEdit.tsx";
import { VariantsEditor } from "../components/VariantsEditor.tsx";
import { contentLocales, errorMessage, locale, plural, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { endedPlans, useOpenRecord } from "../lib/assistant.ts";
import { categoryName, flatten } from "../lib/category-tree.ts";
import { tenantKey } from "../lib/me.ts";
import { formatMoney } from "../lib/money.ts";
import { leftover, setLeftover } from "../lib/new-product.ts";
import {
  type PriceChanges,
  type PriceProblem,
  priceChanges,
  type TypedPrices,
} from "../lib/prices.ts";
import {
  CONTENT_LOCALES,
  type ContentLocale,
  changedParts,
  DraftError,
  draftFromProduct,
  draftToInput,
  type EditorPart,
  emptyDraft,
  errorPart,
  fillAltTextsLeftBlank,
  keepBulkChanges,
  type PartyDraft,
  type Product,
  type ProductDraft,
  type ProductOption,
  type ProductStatus,
  skuBase,
  slugify,
  type UnitMeasure,
} from "../lib/product-form.ts";
import {
  useCategoryTree,
  useMarkets,
  useParameters,
  usePriceLists,
  useTaxCategories,
} from "../lib/queries.ts";
import { STATUSES, statusTone } from "./Products.tsx";

/** "Red / M" from a variant's option values. */
function variantLabel(
  options: readonly ProductOption[],
  values: Record<string, string> | undefined,
): string {
  return options
    .map((o) => {
      const v = o.values.find((x) => x.code === values?.[o.code]);
      if (!v) return "";
      for (const l of contentLocales()) if (v.name_i18n[l]) return v.name_i18n[l];
      return v.code;
    })
    .filter(Boolean)
    .join(" / ");
}

const UNITS: UnitMeasure[] = ["kg", "l", "m", "m2", "pcs"];

/** A titled card with an anchor id; the wrapper keeps it a named region (landmark). */
function Section(props: {
  id: string;
  title: string;
  description?: string;
  children: JSX.Element;
}) {
  return (
    <Card
      id={props.id}
      aria-label={props.title}
      class="min-w-0 scroll-mt-16"
      title={props.title}
      description={props.description}
    >
      {props.children}
    </Card>
  );
}

const FOLDED_PARTS = ["seo", "parameters", "pricing", "compliance", "feeds"] as const;
type FoldedPart = (typeof FOLDED_PARTS)[number];
const isFolded = (part: EditorPart | undefined): part is FoldedPart =>
  (FOLDED_PARTS as readonly (EditorPart | undefined)[]).includes(part);

function Fold(props: {
  id: FoldedPart;
  title: string;
  summary: string | undefined;
  open: boolean;
  onToggle: (open: boolean) => void;
  children: JSX.Element;
}) {
  return (
    <section
      id={props.id}
      aria-label={props.title}
      class="min-w-0 scroll-mt-16 rounded-lg border border-border px-4 py-2"
    >
      <Collapse
        open={props.open}
        onToggle={props.onToggle}
        summary={
          <span class="flex min-w-0 flex-1 flex-wrap items-baseline justify-between gap-x-4">
            <span>{props.title}</span>
            <span class="min-w-0 truncate font-normal text-muted-foreground">
              {props.summary || t("editor.notFilled")}
            </span>
          </span>
        }
      >
        <div class="-ml-5 flex flex-col gap-4 border-t border-border pt-4 pb-2">
          {props.children}
        </div>
      </Collapse>
    </section>
  );
}

function PartyFields(props: {
  legend: string;
  description?: string;
  value: PartyDraft;
  onChange: (key: keyof PartyDraft, value: string) => void;
}) {
  return (
    <FieldGroup legend={props.legend} description={props.description ?? t("editor.contactHint")}>
      <div class="grid gap-4 sm:grid-cols-2">
        <TextField
          label={t("editor.partyName")}
          value={props.value.name}
          onChange={(v) => props.onChange("name", v)}
          maxLength={200}
        />
        <TextField
          label={t("editor.partyEmail")}
          type="email"
          value={props.value.email}
          onChange={(v) => props.onChange("email", v)}
          maxLength={254}
        />
        <TextField
          class="sm:col-span-2"
          label={t("editor.address")}
          value={props.value.address}
          onChange={(v) => props.onChange("address", v)}
          multiline
          rows={2}
          maxLength={500}
        />
        <TextField
          label={t("editor.url")}
          type="url"
          value={props.value.url}
          onChange={(v) => props.onChange("url", v)}
          maxLength={500}
        />
        <TextField
          label={t("editor.phone")}
          type="tel"
          value={props.value.phone}
          onChange={(v) => props.onChange("phone", v)}
          maxLength={50}
        />
      </div>
    </FieldGroup>
  );
}

export default function ProductEditor() {
  const params = useParams();
  return (
    <Show keyed when={params.id}>
      {(id) => <Editor id={id} />}
    </Show>
  );
}

function Editor(props: { id: string }) {
  const params = useParams();
  const navigate = useNavigate();
  const qc = useQueryClient();
  let alive = true;
  onCleanup(() => {
    alive = false;
    setLeftover(undefined);
  });
  const fromNew = leftover()?.id === props.id ? leftover() : undefined;
  const [draft, setDraft] = createStore<ProductDraft>(emptyDraft());
  const [seenPlans, setSeenPlans] = createSignal(endedPlans());
  const outdated = () => endedPlans() > seenPlans();
  const [saveError, setSaveError] = createSignal<{ message: string; part?: EditorPart }>();
  const [confirmDelete, setConfirmDelete] = createSignal(false);
  const [newCountry, setNewCountry] = createSignal("");
  const [language, setLanguage] = createSignal<string>(CONTENT_LOCALES[0]);
  const [open, setOpen] = createStore<Partial<Record<FoldedPart | "prices", boolean>>>({});
  const [typedPrices, setTypedPrices] = createStore<TypedPrices>({ ...fromNew?.prices });
  const [priceProblem, setPriceProblem] = createSignal<PriceProblem>();
  const stock = createStockEdit(fromNew?.stock, () =>
    setLeftover((l) => l && { ...l, stockError: undefined }),
  );

  const product = createQuery(() => ({
    queryKey: tenantKey("product", props.id),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/products/{id}", {
          params: { header: tenantHeader(), path: { id: props.id } },
        }),
      ),
  }));
  const categories = useCategoryTree();
  const parameters = useParameters();
  const taxCategories = useTaxCategories();
  const markets = useMarkets();
  const priceLists = usePriceLists();
  const priceHistory = createQuery(() => priceHistoryQuery(props.id));
  const levels = useProductStock(() => props.id);

  const lists = () => priceLists.data?.items ?? [];
  const priceIn = (history: Schemas["PriceHistory"] | undefined, list: string, variant: string) =>
    history?.items.find((h) => h.price_list_id === list && h.variant_id === variant);
  const unsavedPrices = (
    typed: TypedPrices,
    history: Schemas["PriceHistory"] | undefined,
    saved: Product | undefined,
  ): PriceChanges =>
    priceChanges(
      typed,
      lists().map((l) => l.id),
      (saved?.variants ?? []).map((v) => v.id),
      (list, variant) => priceIn(history, list, variant)?.price ?? undefined,
    );
  const pendingPrices = createMemo(() =>
    unsavedPrices(typedPrices, priceHistory.data, product.data),
  );

  const snapshot = <T,>(value: T): T => JSON.parse(JSON.stringify(value));
  const [loadedProduct, setLoadedProduct] = createSignal<Product>();
  const loaded = () => loadedProduct() !== undefined;
  const load = (p: Product) => {
    setLoadedProduct(snapshot(p));
    setDraft(reconcile(draftFromProduct(p)));
  };
  const changes = createMemo(() => {
    const p = loadedProduct();
    return p ? changedParts(draftFromProduct(p), draft) : [];
  });

  createEffect(() => {
    if (product.data && !loaded()) load(product.data);
  });

  const reloadProduct = async () => {
    const seen = endedPlans();
    void qc.invalidateQueries({ queryKey: tenantKey("price-history", props.id) });
    const r = await product.refetch();
    if (!alive) return;
    if (!r.isSuccess) {
      showToast({ title: errorMessage(r.error), tone: "error", closeLabel: t("common.close") });
      return;
    }
    load(r.data);
    setTypedPrices(reconcile({}));
    setPriceProblem(undefined);
    setSeenPlans(seen);
  };
  useOpenRecord(() => {
    const p = product.data;
    return p
      ? {
          page: "products",
          id: p.id,
          label: categoryName(p, contentLocales()),
          onSaved: () => void reloadProduct(),
        }
      : undefined;
  });
  const translatable = (l: ContentLocale) =>
    CONTENT_LOCALES.some((o) => o !== l && draft.translations[o].name.trim());

  const variants = () =>
    draft.variants
      .filter((v) => v.sku.trim() !== "")
      .map((v) => ({ sku: v.sku, label: variantLabel(draft.options, v.option_values) || v.sku }));

  const priceName = (list: string, variants: string[]) => {
    const found = lists().find((l) => l.id === list);
    const names = variants.map((v) => holdings(v)?.label ?? "").filter(Boolean);
    const currency = found ? priceListLabel(found, lists()) : "";
    return `${t("prices.price", { currency })}: ${names.join(", ")}`;
  };

  const savePrices = async (
    typed: TypedPrices,
    saved: Product,
    header: { "X-Tenant-Id": string },
  ) => {
    const refused: { list: string; name: string; reason: string; problem?: PriceProblem }[] = [];
    const history = await unwrap(
      api.GET("/admin/v1/products/{id}/price-history", {
        params: { header, path: { id: props.id } },
      }),
    );
    const { changes, problems } = unsavedPrices(typed, history, saved);
    for (const problem of problems)
      refused.push({
        list: problem.list,
        name: priceName(problem.list, [problem.variant]),
        reason: t(`errors.${problem.code}`),
        problem,
      });
    for (const { list, items } of changes) {
      try {
        await unwrap(
          api.PUT("/admin/v1/price-lists/{id}/prices", {
            params: { header, path: { id: list } },
            body: { items },
          }),
        );
      } catch (err) {
        const variants = items.map((i) => i.variant_id);
        refused.push({ list, name: priceName(list, variants), reason: errorMessage(err) });
      }
    }
    return refused;
  };

  const save = createMutation(() => ({
    // The tenant is captured when the save starts: switching shops mid-request must neither
    // cache the answer under the new shop nor update this (by then unmounted) screen.
    mutationFn: async () => {
      const mine = snapshot<ProductDraft>(draft);
      const typed = snapshot<TypedPrices>(typedPrices);
      const seen = endedPlans();
      const base = tenantKey();
      const header = tenantHeader();
      const params = { header, path: { id: props.id } };
      const loadedAt = loadedProduct() as Product;
      const priced = pendingPrices().changes.length > 0;
      let saved = product.data ?? loadedAt;
      if (changes().length > 0 || outdated() || !priced) {
        const stored = await unwrap(api.GET("/admin/v1/products/{id}", { params }));
        const body = draftToInput(
          keepBulkChanges(draftFromProduct(loadedAt), mine, draftFromProduct(stored)),
        );
        body.media = fillAltTextsLeftBlank(body.media ?? [], loadedAt.media, stored.media);
        saved = await unwrap(api.PUT("/admin/v1/products/{id}", { params, body }));
      }
      const refused = priced
        ? await savePrices(typed, saved, header).catch((err) =>
            pendingPrices().changes.map(({ list, items }) => ({
              list,
              name: priceName(
                list,
                items.map((i) => i.variant_id),
              ),
              reason: errorMessage(err),
              problem: undefined,
            })),
          )
        : [];
      return { saved, typed, refused, base, seen };
    },
    onSuccess: async ({ saved, typed, refused, base, seen }) => {
      qc.setQueryData([...base, "product", saved.id], saved);
      for (const key of ["products", "inventory", "categories", "parameters"])
        void qc.invalidateQueries({ queryKey: [...base, key] });
      void qc.invalidateQueries({ queryKey: [...base, "ai-marks", "product", saved.id] });
      const history = qc.invalidateQueries({ queryKey: [...base, "price-history"] });
      // Only the screen that started the save reacts (same user, shop, product and still open).
      const here = () =>
        alive && saved.id === params.id && JSON.stringify(base) === JSON.stringify(tenantKey());
      if (!here()) return;
      load(saved);
      setSeenPlans(seen);
      await history;
      if (!here()) return;
      for (const [key, fields] of Object.entries(typed)) {
        const still = refused.some((r) => key.startsWith(`${r.list}/`));
        if (!still && JSON.stringify(typedPrices[key]) === JSON.stringify(fields))
          setTypedPrices(key, undefined);
      }
      const problem = refused.find((r) => r.problem)?.problem;
      setPriceProblem(problem);
      if (problem?.field === "compareAt") setOpen("prices", true);
      if (refused.length > 0) {
        const names = refused.map((r) => r.name).join("; ");
        const reason = [...new Set(refused.map((r) => r.reason))].join(" ");
        setSaveError({ message: t("prices.refused", { names, reason }), part: "prices" });
        document.getElementById("save-error")?.focus();
        return;
      }
      setSaveError(undefined);
      setLeftover((l) => l && { ...l, priceError: undefined });
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
    },
    onError: (err) => {
      if (!alive) return;
      const part =
        err instanceof ApiError || err instanceof DraftError ? errorPart(err.code) : undefined;
      if (isFolded(part)) setOpen(part, true);
      setSaveError({ message: errorMessage(err), part });
      document.getElementById("save-error")?.focus();
    },
  }));
  const submit = () => {
    const problem = pendingPrices().problems[0];
    setPriceProblem(problem);
    if (!problem) return save.mutate();
    if (problem.field === "compareAt") setOpen("prices", true);
    const id = priceFieldId(problem.list, problem.variant, problem.field);
    document.querySelector<HTMLElement>(`[data-price="${id}"]`)?.focus();
  };

  const holdings = (variantId: string) => {
    const saved = product.data;
    const v = saved?.variants.find((x) => x.id === variantId);
    if (!saved || !v) return undefined;
    return {
      label:
        variantLabel(saved.options, v.option_values) ||
        (saved.options.length > 0 ? v.sku : t("editor.wholeProduct")),
      prices: lists().flatMap((l) => {
        const p = priceIn(priceHistory.data, l.id, variantId)?.price;
        return p ? [formatMoney(p.amount_minor, l.currency, locale())] : [];
      }),
      stock: levels.data?.find((l) => l.variant_id === variantId)?.on_hand ?? 0,
    };
  };

  const market = () => markets.data?.items.find((m) => m.is_default);
  const variantsSold = () => {
    const list = lists().find((l) => l.market_ids.includes(market()?.id ?? ""));
    const variants = product.data?.variants ?? [];
    return variants.filter(
      (v) => list && priceIn(priceHistory.data, list.id, v.id)?.omnibus.current_minor != null,
    ).length;
  };
  const statusHint = () => {
    if (draft.status !== "active") return t(`editor.statusHint_${draft.status}`);
    if (product.data?.status !== "active") return t("editor.statusHint_activeSoon");
    if (!priceHistory.data || !priceLists.data || !market()) return undefined;
    if (variantsSold() === 0)
      return t("editor.statusHint_unpriced", { market: market()?.name ?? "" });
    return variantsSold() < product.data.variants.length
      ? t("editor.statusHint_partly")
      : t("editor.statusHint_active");
  };

  const remove = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.DELETE("/admin/v1/products/{id}", {
          params: { header: tenantHeader(), path: { id: props.id } },
        }),
      ),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: tenantKey("products") });
      showToast({ title: t("common.deleted"), closeLabel: t("common.close") });
      navigate("/products");
    },
    onError: (err) =>
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") }),
  }));

  const countries = () =>
    [...new Set((taxCategories.data?.items ?? []).map((c) => c.country))].sort();
  const categoriesFor = (country: string) =>
    (taxCategories.data?.items ?? []).filter((c) => c.country === country);

  const failure = (part?: EditorPart) => (
    <Show when={saveError()?.part === part && saveError()}>
      {(e) => (
        <div id="save-error" tabindex="-1" class="scroll-mt-16 outline-none">
          <Alert tone="error">{e().message}</Alert>
        </div>
      )}
    </Show>
  );
  const fold = (id: FoldedPart) => ({
    id,
    open: open[id] ?? false,
    onToggle: (on: boolean) => setOpen(id, on),
  });

  const parameterNames = () =>
    [
      ...new Set(
        draft.parameters.flatMap((v) => {
          const p = parameters.data?.items.find((x) => x.id === v.parameter_id);
          return p ? [parameterName(p)] : [];
        }),
      ),
    ].join(", ");
  const pricingSummary = () =>
    [
      ...(draft.unit_measure ? [`${draft.unit_quantity} ${t(`units.${draft.unit_measure}`)}`] : []),
      ...Object.entries(draft.tax_categories)
        .sort()
        .map(([country, code]) => `${country}: ${t(`tax.${code as "standard"}`)}`),
    ].join(", ") || t("editor.pricingStandard");
  const complianceSummary = () =>
    [
      draft.manufacturer.name,
      draft.eu_responsible_person.name,
      ...(CONTENT_LOCALES.some((l) => draft.safety_info[l].trim()) ? [t("editor.safetyInfo")] : []),
      ...(CONTENT_LOCALES.some((l) => draft.warnings[l].trim()) ? [t("editor.warnings")] : []),
    ]
      .filter((x) => x.trim())
      .join(", ");

  const languages = (content: (l: ContentLocale) => JSX.Element) => (
    <Tabs
      label={t("editor.languages")}
      value={language()}
      onChange={setLanguage}
      items={CONTENT_LOCALES.map((l: ContentLocale) => ({
        value: l,
        label: (
          <>
            {t(`common.locale_${l}`)}
            <Show when={draft.translations[l].name.trim()}>
              <span class="ml-1 text-success-700" aria-hidden="true">
                •
              </span>
            </Show>
          </>
        ),
        content: () => content(l),
      }))}
    />
  );

  const texts = (l: ContentLocale) => (
    <div class="flex flex-col gap-4">
      <div class="relative">
        <Show when={translatable(l)}>
          <AssistantLink
            class="absolute -top-1 right-0"
            verb="translate"
            name={t(`common.locale_${l}`)}
            request={t("assistant.ask.productTranslate", { language: t(`assistant.into_${l}`) })}
          />
        </Show>
        <TextField
          label={t("editor.name")}
          value={draft.translations[l].name}
          onChange={(v) => setDraft("translations", l, "name", v)}
          maxLength={300}
          required={l === "cs"}
        />
      </div>
      <TextField
        label={t("editor.shortDescription")}
        value={draft.translations[l].short_description}
        onChange={(v) => setDraft("translations", l, "short_description", v)}
        multiline
        rows={2}
        maxLength={1000}
      />
      <div class="relative">
        <AssistantLink
          class="absolute -top-1 right-0"
          name={t("editor.description")}
          request={t("assistant.ask.productDescription", { language: t(`assistant.in_${l}`) })}
        />
        <RichText
          label={t("editor.description")}
          value={draft.translations[l].description_html}
          onChange={(v) => setDraft("translations", l, "description_html", v)}
        />
      </div>
    </div>
  );

  const searchTexts = (l: ContentLocale) => (
    <div class="flex flex-col gap-4">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <p class="text-sm text-muted-foreground">{t("editor.seoHint")}</p>
        <AssistantLink
          name={t("assistant.seoTexts")}
          request={t("assistant.ask.productSeo", { language: t(`assistant.in_${l}`) })}
        />
      </div>
      <TextField
        label={t("editor.seoTitle")}
        value={draft.translations[l].seo_title}
        onChange={(v) => setDraft("translations", l, "seo_title", v)}
        placeholder={draft.translations[l].name}
        maxLength={200}
      />
      <TextField
        label={t("editor.seoDescription")}
        value={draft.translations[l].seo_description}
        onChange={(v) => setDraft("translations", l, "seo_description", v)}
        multiline
        rows={2}
        maxLength={500}
      />
      <TextField
        label={t("editor.slug")}
        description={t("editor.slugHint")}
        value={draft.translations[l].slug}
        onChange={(v) => setDraft("translations", l, "slug", v)}
        placeholder={slugify(draft.translations[l].name)}
        inputClass="figures"
        maxLength={200}
      />
    </div>
  );
  const seoSummary = () => {
    const filled = CONTENT_LOCALES.filter(
      (l) => draft.translations[l].seo_title.trim() || draft.translations[l].seo_description.trim(),
    );
    return filled.length > 0
      ? filled.map((l) => t(`common.locale_${l}`)).join(", ")
      : t("editor.seoFromName");
  };

  const unsaved = () => {
    const { changes: priced, problems } = pendingPrices();
    const prices = priced.reduce((n, c) => n + c.items.length, problems.length);
    return [
      ...changes().map((part) => t(`editor.changed_${part}`)),
      ...(prices > 0 ? [plural("prices.count", prices)] : []),
    ];
  };

  const form = () => (
    <form
      id="product-form"
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
      class="flex flex-col gap-4"
      novalidate
    >
      {failure()}
      <For each={[leftover()?.priceError, leftover()?.stockError].filter((m) => m !== undefined)}>
        {(message) => (
          <Alert tone="warning" live>
            {message}
          </Alert>
        )}
      </For>

      <div class="grid items-start gap-4 @4xl:grid-cols-[minmax(0,1fr)_20rem] @4xl:grid-rows-[auto_1fr]">
        <div class="flex min-w-0 flex-col gap-4">
          <Section
            id="content"
            title={t("editor.content")}
            description={t("editor.translationHint")}
          >
            {failure("content")}
            {languages(texts)}
            <div class="mt-4 empty:hidden">
              <AiMarks entityType="product" entityId={props.id} />
            </div>
          </Section>

          <Section id="media" title={t("editor.media")}>
            {failure("media")}
            <MediaManager
              media={draft.media}
              aiMarksFor={props.id}
              variants={variants()}
              onChange={(m) => setDraft("media", reconcile(m))}
            />
          </Section>

          <Section id="prices" title={t("prices.title")}>
            {failure("prices")}
            <Show
              when={product.data?.variants.length ? product.data : undefined}
              fallback={<p class="text-sm text-muted-foreground">{t("prices.saveFirst")}</p>}
            >
              {(p) => (
                <ProductPrices
                  productId={p().id}
                  typed={typedPrices}
                  setTyped={(key, fields) => {
                    setTypedPrices(key, fields);
                    setPriceProblem(undefined);
                  }}
                  stock={stock}
                  detailsOpen={open.prices ?? false}
                  onDetails={(on) => setOpen("prices", on)}
                  problem={priceProblem()}
                  variants={p().variants.map((v) => ({
                    id: v.id,
                    sku: v.sku,
                    label: holdings(v.id)?.label ?? v.sku,
                  }))}
                />
              )}
            </Show>
            <Show when={product.data?.variants.length && draft.variants.some((v) => !v.id)}>
              <p class="mt-4 text-sm text-muted-foreground">{t("prices.newVariants")}</p>
            </Show>
          </Section>

          <div class="@container min-w-0">
            <Section id="variants" title={t("editor.variants")}>
              {failure("variants")}
              <VariantsEditor
                options={draft.options}
                variants={draft.variants}
                skuBase={skuBase(
                  draft.translations.cs.name ||
                    draft.translations.sk.name ||
                    draft.translations.en.name,
                )}
                invalid={saveError()?.part === "variants"}
                holdings={holdings}
                onDropped={(skus) => {
                  setDraft("media", (media) =>
                    media.map((m) =>
                      skus.includes(m.variant_sku ?? "") ? { ...m, variant_sku: null } : m,
                    ),
                  );
                  setDraft("parameters", (values) =>
                    values.filter((v) => !skus.includes(v.variant_sku ?? "")),
                  );
                }}
                onOptions={(o) => setDraft("options", reconcile(o))}
                onVariants={(v) => setDraft("variants", reconcile(v))}
              />
            </Section>
          </div>
        </div>

        <aside class="flex min-w-0 flex-col gap-4 @4xl:row-span-2">
          <Section id="general" title={t("editor.visibility")}>
            <SelectField
              label={t("editor.status")}
              value={draft.status}
              options={STATUSES.map((s) => ({ value: s, label: t(`status.${s}`) }))}
              description={statusHint()}
              onChange={(v) => setDraft("status", v as ProductStatus)}
            />
          </Section>

          <Section id="categories" title={t("editor.sorting")}>
            <QueryState query={categories}>
              {(tree) => (
                <Show
                  when={tree.items.length > 0}
                  fallback={<p class="text-sm text-muted-foreground">{t("editor.noCategories")}</p>}
                >
                  <fieldset>
                    <legend class="mb-2 text-sm font-semibold text-heading">
                      {t("editor.categories")}
                    </legend>
                    <ul class="flex max-h-72 flex-col gap-1.5 overflow-y-auto">
                      <For each={flatten(tree.items)}>
                        {(row) => (
                          <li style={{ "padding-left": `${row.depth * 1.25}rem` }}>
                            <Checkbox
                              label={categoryName(row.node, contentLocales())}
                              checked={draft.category_ids.includes(row.node.id)}
                              onChange={(on) =>
                                setDraft(
                                  "category_ids",
                                  on
                                    ? [...draft.category_ids, row.node.id]
                                    : draft.category_ids.filter((id) => id !== row.node.id),
                                )
                              }
                            />
                          </li>
                        )}
                      </For>
                    </ul>
                  </fieldset>
                </Show>
              )}
            </QueryState>
            <TextField
              class="mt-4"
              label={t("editor.brand")}
              value={draft.brand}
              onChange={(v) => setDraft("brand", v)}
              maxLength={200}
            />
          </Section>
        </aside>

        <div class="flex min-w-0 flex-col gap-3">
          <Fold {...fold("seo")} title={t("editor.seo")} summary={seoSummary()}>
            {failure("seo")}
            {languages(searchTexts)}
          </Fold>

          <Fold {...fold("parameters")} title={t("editor.parameters")} summary={parameterNames()}>
            {failure("parameters")}
            <QueryState query={parameters}>
              {(page) => (
                <>
                  <Show when={page.truncated}>
                    <Alert tone="warning">
                      {t("parameters.truncated", { count: page.items.length })}
                    </Alert>
                  </Show>
                  <ParameterValues
                    parameters={page.items}
                    values={draft.parameters}
                    variants={variants()}
                    onChange={(v) => setDraft("parameters", reconcile(v))}
                  />
                </>
              )}
            </QueryState>
          </Fold>

          <Fold {...fold("pricing")} title={t("editor.pricing")} summary={pricingSummary()}>
            {failure("pricing")}
            <div class="grid max-w-md gap-4 sm:grid-cols-2">
              <SelectField
                label={t("editor.unitMeasure")}
                value={draft.unit_measure}
                options={[
                  { value: "", label: t("common.none") },
                  ...UNITS.map((u) => ({ value: u, label: t(`units.${u}`) })),
                ]}
                onChange={(v) => setDraft("unit_measure", v as UnitMeasure | "")}
              />
              <TextField
                label={t("editor.unitQuantity")}
                inputMode="decimal"
                inputClass="figures text-right"
                value={draft.unit_quantity}
                onChange={(v) => setDraft("unit_quantity", v)}
                disabled={draft.unit_measure === ""}
              />
            </div>
            <p class="-mt-2 text-sm text-muted-foreground">{t("editor.unitHint")}</p>
            <FieldGroup legend={t("editor.taxTitle")} description={t("editor.taxHint")}>
              <For each={Object.keys(draft.tax_categories).sort()}>
                {(country) => (
                  <div class="flex flex-wrap items-end gap-2">
                    <SelectField
                      class="w-64 max-w-full"
                      label={`${t("editor.taxCategory")} (${country})`}
                      value={draft.tax_categories[country] ?? "standard"}
                      options={categoriesFor(country).map((c) => ({
                        value: c.code,
                        label: `${t(`tax.${c.code as "standard"}`)} · ${c.rate} %`,
                      }))}
                      onChange={(v) => setDraft("tax_categories", country, v)}
                    />
                    <Button
                      category="tertiary"
                      iconOnly
                      icon="remove"
                      aria-label={`${t("common.remove")}: ${country}`}
                      onClick={() => {
                        const rest = Object.entries(draft.tax_categories).filter(
                          ([c]) => c !== country,
                        );
                        setDraft("tax_categories", reconcile(Object.fromEntries(rest)));
                      }}
                    />
                  </div>
                )}
              </For>
              <div class="flex items-end gap-2">
                <SelectField
                  class="w-40"
                  label={t("editor.country")}
                  value={newCountry()}
                  options={[
                    { value: "", label: "—" },
                    ...countries()
                      .filter((c) => !(c in draft.tax_categories))
                      .map((c) => ({ value: c, label: c })),
                  ]}
                  onChange={setNewCountry}
                />
                <Button
                  disabled={!newCountry()}
                  onClick={() => {
                    const c = newCountry();
                    const first = categoriesFor(c).find((x) => x.code !== "standard");
                    setDraft("tax_categories", c, first?.code ?? "standard");
                    setNewCountry("");
                  }}
                >
                  {t("editor.addCountry")}
                </Button>
              </div>
            </FieldGroup>
          </Fold>

          <Fold
            {...fold("compliance")}
            title={t("editor.compliance")}
            summary={complianceSummary()}
          >
            {failure("compliance")}
            <PartyFields
              legend={t("editor.manufacturer")}
              value={draft.manufacturer}
              onChange={(k, v) => setDraft("manufacturer", k, v)}
            />
            <PartyFields
              legend={t("editor.euResponsible")}
              description={`${t("editor.euResponsibleHint")} ${t("editor.contactHint")}`}
              value={draft.eu_responsible_person}
              onChange={(k, v) => setDraft("eu_responsible_person", k, v)}
            />
            <For each={["safety_info", "warnings"] as const}>
              {(field) => {
                const legend = () =>
                  t(field === "warnings" ? "editor.warnings" : "editor.safetyInfo");
                return (
                  <FieldGroup legend={legend()}>
                    <div class="grid gap-4 sm:grid-cols-3">
                      <For each={CONTENT_LOCALES}>
                        {(l) => (
                          <TextField
                            label={`${legend()} (${l})`}
                            value={draft[field][l]}
                            onChange={(v) => setDraft(field, l, v)}
                            multiline
                            rows={3}
                          />
                        )}
                      </For>
                    </div>
                  </FieldGroup>
                );
              }}
            </For>
          </Fold>

          <Fold
            {...fold("feeds")}
            title={t("editor.feeds")}
            summary={[draft.google_category, draft.heureka_category]
              .filter((x) => x.trim())
              .join(", ")}
          >
            {failure("feeds")}
            <p class="text-sm text-muted-foreground">{t("editor.feedsHint")}</p>
            <TextField
              label={t("editor.googleCategory")}
              value={draft.google_category}
              onChange={(v) => setDraft("google_category", v)}
              maxLength={500}
            />
            <TextField
              label={t("editor.heurekaCategory")}
              value={draft.heureka_category}
              onChange={(v) => setDraft("heureka_category", v)}
              maxLength={500}
            />
          </Fold>
        </div>
      </div>

      {/* Form footer (Pajamas): Save comes after the fields in tab order, so a keyboard user
          reaches it right after editing. */}
      <div class="sticky bottom-0 z-10 flex flex-wrap items-center gap-3 border-t border-border bg-background py-3">
        <Show when={outdated()}>
          <Alert
            tone="warning"
            live
            class="w-full"
            actions={
              <Button onClick={() => void reloadProduct()} loading={product.isFetching}>
                {t("editor.loadSaved")}
              </Button>
            }
          >
            {t("editor.outdated")}
          </Alert>
        </Show>
        <Button type="submit" variant="confirm" loading={save.isPending}>
          {t("editor.save")}
        </Button>
        <Show when={unsaved().length > 0}>
          <p class="min-w-0 flex-1 text-sm text-muted-foreground" aria-live="polite">
            {t("editor.unsaved", { parts: unsaved().join(", ") })}
          </p>
        </Show>
      </div>
    </form>
  );

  const name = () => (product.data ? categoryName(product.data, contentLocales()) : "");
  const shopHref = () => {
    const p = product.data;
    const own = p?.translations.find((x) => x.locale === market()?.default_locale);
    const slug = (own ?? p?.translations[0])?.slug;
    return p?.status === "active" && variantsSold() > 0 && slug && markets.data?.shop_url
      ? `${markets.data.shop_url}/p/${slug}`
      : undefined;
  };
  const jump = (id: string) => (
    <Button
      size="small"
      onClick={() => {
        const part = document.getElementById(id);
        part?.scrollIntoView();
        part?.querySelector<HTMLElement>("input, select, textarea, a, button")?.focus({
          preventScroll: true,
        });
      }}
    >
      {t(id === "prices" ? "prices.title" : "editor.visibility")}
    </Button>
  );

  return (
    <>
      <PageHeader
        title={name() || t("nav.products")}
        back={{ href: "/products", label: t("nav.products") }}
        description={
          <Show when={product.data}>
            {(p) => <Badge tone={statusTone[p().status]}>{t(`status.${p().status}`)}</Badge>}
          </Show>
        }
        actions={
          <Show when={loaded()}>
            <Show when={shopHref()}>
              {(href) => (
                <a href={href()} target="_blank" rel="noreferrer" class={buttonClass()}>
                  <Icon name="external-link" />
                  {t("editor.viewInShop")}
                </a>
              )}
            </Show>
            <Menu
              trigger={
                <>
                  {t("common.moreActions")}
                  <Icon name="chevron-down" />
                </>
              }
              triggerLabel={t("common.moreActions")}
              triggerClass={buttonClass()}
              items={[
                {
                  label: t("editor.deleteProduct"),
                  icon: "remove",
                  danger: true,
                  onSelect: () => setConfirmDelete(true),
                },
              ]}
            />
          </Show>
        }
      />
      <Show when={loaded()}>
        <nav aria-label={t("editor.jump")} class="mb-4 flex flex-wrap gap-2 @4xl:hidden">
          {jump("prices")}
          {jump("general")}
        </nav>
      </Show>
      <Show
        when={loaded()}
        fallback={
          <Show
            when={!(product.error instanceof ApiError && product.error.status === 404)}
            fallback={<ErrorState title={t("editor.notFound")} />}
          >
            <QueryState query={product}>{() => null}</QueryState>
          </Show>
        }
      >
        {form()}
      </Show>
      <ConfirmDialog
        open={confirmDelete()}
        onOpenChange={setConfirmDelete}
        title={t("editor.deleteTitle")}
        description={t("editor.deleteDesc")}
        confirmLabel={t("common.delete")}
        cancelLabel={t("common.cancel")}
        danger
        pending={remove.isPending}
        onConfirm={() => remove.mutate()}
      />
    </>
  );
}
