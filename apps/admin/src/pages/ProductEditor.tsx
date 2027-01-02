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
import { useLocation, useNavigate, useParams } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  type JSX,
  on,
  onCleanup,
  Show,
} from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import { AiMarks } from "../components/AiMarks.tsx";
import { AssistantLink } from "../components/AssistantLink.tsx";
import { MediaManager } from "../components/MediaManager.tsx";
import { useHashTarget } from "../components/order/shared.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { ParameterValues, parameterName } from "../components/ParameterValues.tsx";
import { PlanWay } from "../components/Plan.tsx";
import {
  ProductPrices,
  priceFieldId,
  priceHistoryQuery,
  priceListLabel,
  useProductStock,
} from "../components/ProductPrices.tsx";
import { RemoveVariants } from "../components/RemoveVariants.tsx";
import { RichText } from "../components/RichText.tsx";
import { SizeGuideSelect, whereShown } from "../components/SizeGuideSelect.tsx";
import { createStockEdit } from "../components/StockEdit.tsx";
import {
  eanWrong,
  VariantDetails,
  VariantsEditor,
  variantLabel,
} from "../components/VariantsEditor.tsx";
import { contentLocales, errorMessage, locale, plural, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { endedPlans, useOpenRecord } from "../lib/assistant.ts";
import { categoryName, flatten } from "../lib/category-tree.ts";
import { firstContent, useContentPages } from "../lib/content-api.ts";
import { pageState } from "../lib/content-form.ts";
import { tenantKey } from "../lib/me.ts";
import { formatMoney } from "../lib/money.ts";
import { leftover, setLeftover } from "../lib/new-product.ts";
import {
  type PriceChanges,
  type PriceRefusal,
  priceChanges,
  priceKey,
  type TypedPrices,
  typedFields,
} from "../lib/prices.ts";
import { STATUSES } from "../lib/product-filter.ts";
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
  finalSkus,
  isNew,
  keepBulkChanges,
  type PartyDraft,
  type Product,
  type ProductDraft,
  type ProductStatus,
  removedVariants,
  slugify,
  type UnitMeasure,
  type VariantDraft,
  withVariants,
} from "../lib/product-form.ts";
import {
  useCategoryTree,
  useMarkets,
  useParameters,
  usePriceLists,
  useTaxCategories,
} from "../lib/queries.ts";
import { statusTone } from "./Products.tsx";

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

/** Tailwind's `@lg`, where the table of prices and stock becomes one column. */
const ONE_COLUMN_PX = 512;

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
  const [saveError, setSaveError] = createSignal<{
    message: string;
    part?: EditorPart;
    error?: unknown;
  }>();
  const [confirmDelete, setConfirmDelete] = createSignal(false);
  const [newCountry, setNewCountry] = createSignal("");
  const [pickedLanguage, setLanguage] = createSignal<string>();
  const linked = useLocation().hash.slice(1);
  const [open, setOpen] = createStore<Partial<Record<FoldedPart | "prices", boolean>>>({
    [linked]: true,
  });
  const [typedPrices, setTypedPrices] = createStore<TypedPrices>({ ...fromNew?.prices });
  const [refusedPrices, setRefusedPrices] = createSignal<PriceRefusal[]>([]);
  const [nextVariants, setNextVariants] = createSignal<VariantDraft[]>();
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
  const pages = useContentPages();
  const categoryGuide = createQuery(() => {
    const category_id = [...draft.category_ids].sort();
    return {
      queryKey: tenantKey("categories", "size-guide", category_id),
      queryFn: () =>
        unwrap(
          api.GET("/admin/v1/categories/size-guide", {
            params: { header: tenantHeader(), query: { category_id } },
          }),
        ),
    };
  });
  const inheritedGuide = () => {
    const from = categoryGuide.data?.size_guide;
    if (!categoryGuide.data) return "";
    const page = pages.data?.items.find((p) => p.id === from?.page_id);
    const row = flatten(categories.data?.items ?? []).find((r) => r.node.id === from?.category_id);
    if (!page || !row) return t("sizeGuide.none");
    const names = {
      guide: firstContent(page.title),
      category: categoryName(row.node, contentLocales()),
    };
    return pageState(page) === "published"
      ? `${t("sizeGuide.fromCategory", names)} ${whereShown(page)}`
      : t("sizeGuide.fromHidden", names);
  };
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
    variants: string[],
  ): PriceChanges =>
    priceChanges(
      typed,
      lists().map((l) => l.id),
      variants,
      (list, variant) => priceIn(history, list, variant)?.price ?? undefined,
    );
  const pendingPrices = createMemo(() =>
    unsavedPrices(
      typedPrices,
      priceHistory.data,
      draft.variants.map((v) => v.key),
    ),
  );

  const snapshot = <T,>(value: T): T => JSON.parse(JSON.stringify(value));
  const [loadedProduct, setLoadedProduct] = createSignal<Product>();
  const loaded = () => loadedProduct() !== undefined;
  const load = (p: Product) => {
    setLoadedProduct(snapshot(p));
    setDraft(reconcile(draftFromProduct(p)));
  };
  const savedDraft = createMemo(() => {
    const p = loadedProduct();
    return p ? draftFromProduct(p) : emptyDraft();
  });
  const changes = createMemo(() => (loaded() ? changedParts(savedDraft(), draft) : []));

  createEffect(() => {
    if (product.data && !loaded()) load(product.data);
  });

  const [uploading, setUploading] = createSignal(false);
  const [reloading, setReloading] = createSignal(false);
  const locked = () => save.isPending || reloading();
  let reloadWaits = false;
  const reloadProduct = async (keepPrices = false) => {
    if (save.isPending) {
      reloadWaits = true;
      return;
    }
    setReloading(true);
    const seen = endedPlans();
    void qc.invalidateQueries({ queryKey: tenantKey("price-history", props.id) });
    const r = await product.refetch();
    if (!alive) return;
    if (r.isSuccess) {
      load(r.data);
      setSeenPlans(seen);
      if (!keepPrices) {
        setTypedPrices(reconcile({}));
        setRefusedPrices([]);
      }
    } else {
      showToast({ title: errorMessage(r.error), tone: "error", closeLabel: t("common.close") });
      setSeenPlans(-1);
    }
    setReloading(false);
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

  const variantName = (v: Pick<VariantDraft, "values">) =>
    variantLabel(draft.options, v) ??
    variantLabel(savedDraft().options, v) ??
    t("editor.unsavedVariant");
  const variants = () => draft.variants.map((v) => ({ key: v.key, label: variantName(v) }));
  const skus = createMemo(() => finalSkus(draft, loadedProduct()));
  const setVariants = (next: VariantDraft[]) => {
    const parts = withVariants(draft, next);
    setDraft("variants", reconcile(parts.variants));
    setDraft("media", reconcile(parts.media));
    setDraft("parameters", reconcile(parts.parameters));
    setNextVariants(undefined);
  };

  const changeVariants = (next: VariantDraft[]) =>
    removedVariants(draft, next).length > 0 ? setNextVariants(next) : setVariants(next);
  const [narrow, setNarrow] = createSignal(false);
  const watchWidth = (el: HTMLElement) => {
    const observer = new ResizeObserver(
      ([entry]) => entry && setNarrow(entry.contentRect.width < ONE_COLUMN_PX),
    );
    observer.observe(el);
    onCleanup(() => observer.disconnect());
  };

  const currency = (list: string) => {
    const found = lists().find((l) => l.id === list);
    return found ? priceListLabel(found, lists()) : "";
  };
  const savedName = (key: string) => {
    const v = savedDraft().variants.find((x) => x.key === key);
    return (v && variantLabel(savedDraft().options, v)) ?? "";
  };
  const refusal = (list: string, variant: string, err: unknown): PriceRefusal => ({
    list,
    variant,
    field: err instanceof ApiError && err.code === "invalid_compare_at" ? "compareAt" : "price",
    message: errorMessage(err),
  });
  const savePrices = async (
    typed: TypedPrices,
    variants: string[],
    header: { "X-Tenant-Id": string },
  ): Promise<PriceRefusal[]> => {
    const history = await unwrap(
      api.GET("/admin/v1/products/{id}/price-history", {
        params: { header, path: { id: props.id } },
      }),
    );
    const { changes, problems } = unsavedPrices(typed, history, variants);
    const put = async (list: string, items: Schemas["PriceItem"][]): Promise<PriceRefusal[]> => {
      try {
        const params = { header, path: { id: list } };
        await unwrap(api.PUT("/admin/v1/price-lists/{id}/prices", { params, body: { items } }));
        return [];
      } catch (err) {
        const someItemIsWrong = err instanceof ApiError && err.status === 422;
        if (someItemIsWrong && items.length > 1) {
          const answers = [];
          for (const item of items) answers.push(...(await put(list, [item])));
          return answers;
        }
        return items.map((i) => refusal(list, i.variant_id, err));
      }
    };
    const refused: PriceRefusal[] = problems.map((p) => ({ ...p, message: t(`errors.${p.code}`) }));
    for (const { list, items } of changes) refused.push(...(await put(list, items)));
    return refused;
  };
  const showRefused = (refused: PriceRefusal[]) => {
    setRefusedPrices(refused);
    if (refused.some((r) => r.field === "compareAt")) setOpen("prices", true);
  };
  const priceField = ({ list, variant, field }: Omit<PriceRefusal, "message">) =>
    document.querySelector<HTMLElement>(`[data-price="${priceFieldId(list, variant, field)}"]`);

  useHashTarget(() => loaded() && priceHistory.data && levels.data, "start");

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
      const before = savedDraft();
      const { changes: priced } = pendingPrices();
      let saved: Product | undefined;
      if (changes().length > 0 || outdated() || priced.length === 0) {
        const stored = await unwrap(api.GET("/admin/v1/products/{id}", { params }));
        const body = draftToInput(keepBulkChanges(before, mine, draftFromProduct(stored)), stored);
        body.media = fillAltTextsLeftBlank(body.media ?? [], loadedAt.media, stored.media);
        saved = await unwrap(api.PUT("/admin/v1/products/{id}", { params, body }));
      }
      const variants = (saved ?? loadedAt).variants.map((v) => v.id);
      const refused =
        priced.length === 0
          ? []
          : await savePrices(typed, variants, header).catch((err) =>
              priced.flatMap(({ list, items }) =>
                items.map((i) => refusal(list, i.variant_id, err)),
              ),
            );
      return { saved, typed, refused, base, seen };
    },
    onSuccess: async ({ saved, typed, refused, base, seen }) => {
      if (saved) qc.setQueryData([...base, "product", props.id], saved);
      for (const key of ["products", "inventory", "categories", "parameters"])
        void qc.invalidateQueries({ queryKey: [...base, key] });
      void qc.invalidateQueries({ queryKey: [...base, "ai-marks", "product", props.id] });
      const history = qc.invalidateQueries({ queryKey: [...base, "price-history"] });
      // Only the screen that started the save reacts (same user, shop, product and still open).
      const here = () => alive && JSON.stringify(base) === JSON.stringify(tenantKey());
      if (!here()) return;
      if (saved) {
        load(saved);
        setSeenPlans(seen);
      }
      await history;
      if (!here()) return;
      for (const key of Object.keys(typed))
        if (!refused.some((r) => key === priceKey(r.list, r.variant)))
          setTypedPrices(key, undefined);
      showRefused(refused);
      if (refused.length > 0) {
        const names = [...new Set(refused.map((r) => r.list))].map((list) => {
          const variants = refused.filter((r) => r.list === list).map((r) => savedName(r.variant));
          const label = t("prices.price", { currency: currency(list) });
          return `${label}: ${variants.join(", ")}`;
        });
        const reason = [...new Set(refused.map((r) => r.message))].join(" ");
        const message = t("prices.refused", { names: names.join("; "), reason });
        setSaveError({ message, part: "prices" });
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
      setSaveError({ message: errorMessage(err), part, error: err });
    },
  }));
  let formElement!: HTMLFormElement;
  let focusBack: HTMLElement | null = null;
  createEffect(
    on(
      locked,
      (running) => {
        if (running) return;
        if (reloadWaits) {
          reloadWaits = false;
          if (save.isSuccess) return void reloadProduct(true);
          setSeenPlans(-1);
        }
        const [refused] = refusedPrices();
        const next = save.isError
          ? document.getElementById("save-error")
          : refused
            ? priceField(refused)
            : focusBack;
        const at = document.activeElement;
        const here = !at || at.contains(formElement) || formElement.contains(at);
        if (focusBack && here) next?.focus();
        focusBack = null;
      },
      { defer: true },
    ),
  );
  const submit = (e: SubmitEvent) => {
    e.preventDefault();
    const problems = pendingPrices().problems.map((p) => ({
      ...p,
      message: t(`errors.${p.code}`),
    }));
    showRefused(problems);
    if (problems[0]) return priceField(problems[0])?.focus();
    const at = document.activeElement;
    focusBack = (formElement.contains(at) ? at : e.submitter) as HTMLElement | null;
    save.mutate();
  };

  const holdings = (key: string) => {
    if (!priceLists.data || !priceHistory.data || !levels.data) return undefined;
    return {
      prices: lists().flatMap((l) => {
        const p = priceIn(priceHistory.data, l.id, key)?.price;
        return p ? [formatMoney(p.amount_minor, l.currency, locale())] : [];
      }),
      stock: levels.data.find((l) => l.variant_id === key)?.on_hand ?? 0,
    };
  };
  /** What is typed for a variant and not saved, e.g. "320 CZK, compare-at 700 CZK". */
  const typedAmounts = (key: string) =>
    lists().flatMap(({ id }) =>
      typedFields(
        typedPrices[priceKey(id, key)],
        priceIn(priceHistory.data, id, key)?.price ?? undefined,
      ).map(([field, text]) => {
        const price = text
          ? `${text} ${currency(id)}`
          : t("prices.cleared", { currency: currency(id) });
        return field === "price" ? price : t("prices.typedCompareAt", { price });
      }),
    );
  const afterSaving = (key: string) =>
    pendingPrices().problems.some((p) => p.variant === key) ? "" : typedAmounts(key).join(", ");
  const removing = () => {
    const next = nextVariants();
    if (!next) return [];
    return removedVariants(draft, next).map(({ key, pictures, parameters: own }) => ({
      name: variantName(draft.variants.find((v) => v.key === key) as VariantDraft),
      holdings: isNew(key) ? undefined : holdings(key),
      typed: typedAmounts(key),
      pictures,
      parameters: own.map((id) => {
        const p = parameters.data?.items.find((x) => x.id === id);
        return p ? parameterName(p) : t("editor.parameter");
      }),
    }));
  };

  const pricedVariants = createMemo(
    () =>
      (loadedProduct()?.variants ?? []).map((v) => ({
        id: v.id,
        sku: v.sku,
        label: savedName(v.id),
        removed: !draft.variants.some((d) => d.key === v.id),
      })),
    [],
    { equals: (a, b) => JSON.stringify(a) === JSON.stringify(b) },
  );

  const market = () => markets.data?.items.find((m) => m.is_default);
  const mainLanguage = () =>
    CONTENT_LOCALES.find((l) => l === market()?.default_locale) ?? CONTENT_LOCALES[0];
  const language = () => pickedLanguage() ?? mainLanguage();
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
          <Alert tone="error">
            {e().message} <PlanWay error={e().error} />
          </Alert>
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
              <span
                class="ml-1 text-success-700 group-data-[selected]:text-current"
                aria-hidden="true"
              >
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
          required={l === mainLanguage()}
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
      ref={formElement}
      id="product-form"
      onSubmit={submit}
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

      <div
        inert={locked()}
        class="grid items-start gap-4 @4xl:grid-cols-[minmax(0,1fr)_20rem] @4xl:grid-rows-[auto_1fr]"
      >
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
              onUploading={setUploading}
            />
          </Section>

          <Section id="prices" title={t("prices.title")}>
            {failure("prices")}
            <Show
              when={pricedVariants().length > 0}
              fallback={<p class="text-sm text-muted-foreground">{t("prices.saveFirst")}</p>}
            >
              <div ref={watchWidth}>
                <ProductPrices
                  narrow={narrow()}
                  mustOpen={(id) => {
                    const v = draft.variants.find((x) => x.key === id);
                    return saveError()?.part === "variants" || (v !== undefined && eanWrong(v));
                  }}
                  details={(id) => (
                    <Show when={draft.variants.find((x) => x.key === id)}>
                      {(v) => (
                        <VariantDetails
                          variant={v()}
                          name={variantName(v())}
                          sku={skus().get(id)}
                          onChange={(patch) =>
                            changeVariants(
                              draft.variants.map((x) => (x.key === id ? { ...x, ...patch } : x)),
                            )
                          }
                          onDefault={() =>
                            changeVariants(
                              draft.variants.map((x) => ({ ...x, is_default: x.key === id })),
                            )
                          }
                          onRemove={() =>
                            changeVariants(draft.variants.filter((x) => x.key !== id))
                          }
                        />
                      )}
                    </Show>
                  )}
                  productId={props.id}
                  typed={typedPrices}
                  setTyped={(key, fields) => {
                    setTypedPrices(key, fields);
                    setRefusedPrices((list) =>
                      list.filter((r) => priceKey(r.list, r.variant) !== key),
                    );
                  }}
                  stock={stock}
                  detailsOpen={open.prices ?? false}
                  onDetails={(on) => setOpen("prices", on)}
                  refused={refusedPrices()}
                  variants={pricedVariants()}
                />
              </div>
            </Show>
            <Show when={pricedVariants().length > 0 && draft.variants.some((v) => isNew(v.key))}>
              <p class="mt-4 text-sm text-muted-foreground">{t("prices.newVariants")}</p>
            </Show>
          </Section>

          <div class="@container min-w-0">
            <Section id="variants" title={t("editor.variants")}>
              {failure("variants")}
              <VariantsEditor
                options={draft.options}
                variants={draft.variants}
                invalid={saveError()?.part === "variants"}
                skus={skus()}
                name={variantName}
                holdings={holdings}
                afterSaving={afterSaving}
                onOptions={(o) => setDraft("options", reconcile(o))}
                savedElsewhere={narrow() && pricedVariants().length > 0}
                onVariants={changeVariants}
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
            <div class="mt-4">
              <SizeGuideSelect
                value={draft.size_guide_id}
                onChange={(id) => setDraft("size_guide_id", id)}
                none={t("sizeGuide.byCategory")}
                noneHint={inheritedGuide()}
              />
            </div>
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

      {/* Form footer: Save comes after the fields in tab order, so a keyboard user
          reaches it right after editing. */}
      <div class="sticky bottom-(--bottom-bar) z-10 flex flex-wrap items-center gap-3 border-t border-border bg-ground py-3">
        <Show when={outdated()}>
          <Alert
            tone="warning"
            live
            class="w-full"
            actions={
              <Button
                onClick={() => void reloadProduct()}
                loading={reloading()}
                disabled={save.isPending}
              >
                {t("editor.loadSaved")}
              </Button>
            }
          >
            {t("editor.outdated")}
          </Alert>
        </Show>
        <Button type="submit" variant="confirm" loading={locked()} disabled={uploading()}>
          {t(save.isPending ? "editor.saving" : "editor.save")}
        </Button>
        <Show when={uploading()}>
          <p class="text-sm text-muted-foreground" aria-live="polite">
            {t("editor.waitForUpload")}
          </p>
        </Show>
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
    const [p, m, shop] = [product.data, market(), markets.data?.shop_url];
    if (p?.status !== "active" || variantsSold() === 0 || !m || !shop) return undefined;
    const locale = [m.default_locale, ...m.locales].find((l) =>
      p.translations.some((x) => x.locale === l),
    );
    const slug = p.translations.find((x) => x.locale === locale)?.slug;
    return slug && `${shop}${locale === m.default_locale ? "" : `/${locale}`}/p/${slug}`;
  };
  const jump = (id: string, label: string) => (
    <Button
      size="small"
      category="tertiary"
      icon="chevron-down"
      onClick={() => {
        const part = document.getElementById(id);
        part?.scrollIntoView();
        part?.querySelector<HTMLElement>("input, select, textarea, a, button")?.focus({
          preventScroll: true,
        });
      }}
    >
      {label}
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
        <nav aria-label={t("editor.jump")} class="-mt-2 mb-3 -ml-3 flex flex-wrap gap-1">
          {jump("prices", t("prices.title"))}
          {jump("variants", t("editor.variants"))}
          <span class="contents @4xl:hidden">{jump("general", t("editor.visibility"))}</span>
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
      <RemoveVariants
        variants={removing()}
        waitFor={[priceLists, priceHistory, levels, parameters]}
        onCancel={() => setNextVariants(undefined)}
        onConfirm={() => setVariants(nextVariants() ?? draft.variants)}
      />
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
