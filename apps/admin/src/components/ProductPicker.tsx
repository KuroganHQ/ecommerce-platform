import { Checkbox, SearchBox } from "@platform/ui";
import { createQuery } from "@tanstack/solid-query";
import { createSignal, For, type JSX } from "solid-js";
import { errorMessage, productName, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";
import { ProductThumb } from "./ProductThumb.tsx";

type Product = Schemas["ProductSummary"];

/** The listed products `ids`, looked up page by page. ponytail: the newest 2 000 products. */
async function findProducts(ids: string[]): Promise<Product[]> {
  const header = tenantHeader();
  const found: Product[] = [];
  let cursor: string | undefined;
  for (let page = 0; page < 20 && found.length < ids.length; page++) {
    const answer = await unwrap(
      api.GET("/admin/v1/products", { params: { header, query: { limit: 100, cursor } } }),
    );
    found.push(...answer.items.filter((p) => ids.includes(p.id)));
    cursor = answer.next_cursor ?? undefined;
    if (!cursor) break;
  }
  return found;
}

/** Search-and-tick product selection (ids), for sale targets. */
export function ProductPicker(props: { value: string[]; onChange: (ids: string[]) => void }) {
  const [q, setQ] = createSignal("");
  // Ticked products, so they stay listed when the search changes.
  const [ticked, setTicked] = createSignal<Record<string, Product>>({});
  const initial = [...props.value];
  const stored = createQuery(() => ({
    queryKey: tenantKey("product-picker-stored", initial),
    queryFn: () => findProducts(initial),
    enabled: initial.length > 0,
  }));
  const results = createQuery(() => ({
    queryKey: tenantKey("product-picker", q().trim()),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/products", {
          params: { header: tenantHeader(), query: { q: q().trim() || undefined, limit: 20 } },
        }),
      ),
  }));
  const toggle = (p: Product, on: boolean) => {
    setTicked({ ...ticked(), [p.id]: p });
    props.onChange(on ? [...props.value, p.id] : props.value.filter((x) => x !== p.id));
  };
  const known = (id: string) => ticked()[id] ?? stored.data?.find((p) => p.id === id);
  const named = (p: Product): JSX.Element => (
    <span class="flex items-center gap-2">
      <ProductThumb image={p.image} />
      {productName(p.name)}
    </span>
  );
  const selectedOnly = () =>
    props.value.filter((id) => !results.data?.items.some((p) => p.id === id));

  return (
    <div class="flex flex-col gap-2">
      <SearchBox
        label={t("sales.productSearch")}
        placeholder={t("sales.productSearch")}
        clearLabel={t("common.clearSearch")}
        value={q()}
        onChange={setQ}
      />
      <ul class="flex max-h-64 flex-col gap-2 overflow-y-auto rounded-md border border-border px-3 py-2 empty:hidden">
        <For each={selectedOnly()}>
          {(id) => (
            <li>
              <Checkbox
                label={(() => {
                  const p = known(id);
                  if (p) return named(p);
                  return stored.isPending ? t("common.loading") : t("products.gone");
                })()}
                checked
                onChange={() => props.onChange(props.value.filter((x) => x !== id))}
              />
            </li>
          )}
        </For>
        <For each={results.data?.items ?? []}>
          {(p) => (
            <li>
              <Checkbox
                label={named(p)}
                checked={props.value.includes(p.id)}
                onChange={(on) => toggle(p, on)}
              />
            </li>
          )}
        </For>
      </ul>
      <p role="status" class="text-xs text-muted-foreground">
        {results.isPending
          ? t("common.loading")
          : results.isError
            ? errorMessage(results.error)
            : (results.data?.items.length ?? 0) === 0
              ? t("products.noMatches")
              : ""}
      </p>
    </div>
  );
}
