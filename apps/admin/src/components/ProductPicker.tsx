import { Checkbox, SearchBox } from "@platform/ui";
import { createQuery } from "@tanstack/solid-query";
import { createSignal, For } from "solid-js";
import { errorMessage, productName, t } from "../i18n/index.ts";
import { api, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";

/** Search-and-tick product selection (ids), for sale targets. */
export function ProductPicker(props: {
  value: string[];
  onChange: (ids: string[]) => void;
  onPick?: (id: string, name: string) => void;
}) {
  const [q, setQ] = createSignal("");
  // Names of ticked products, so they stay listed when the search changes.
  const [names, setNames] = createSignal<Record<string, string>>({});
  const results = createQuery(() => ({
    queryKey: tenantKey("product-picker", q().trim()),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/products", {
          params: { header: tenantHeader(), query: { q: q().trim() || undefined, limit: 20 } },
        }),
      ),
  }));
  const toggle = (id: string, name: string, on: boolean) => {
    setNames({ ...names(), [id]: name });
    if (on) props.onPick?.(id, name);
    props.onChange(on ? [...props.value, id] : props.value.filter((x) => x !== id));
  };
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
      <ul class="flex max-h-48 flex-col gap-2 overflow-y-auto rounded-md border border-border px-3 py-2 empty:hidden">
        <For each={selectedOnly()}>
          {(id) => (
            <li>
              <Checkbox
                label={names()[id] ?? id}
                checked
                onChange={() => toggle(id, names()[id] ?? id, false)}
              />
            </li>
          )}
        </For>
        <For each={results.data?.items ?? []}>
          {(p) => (
            <li>
              <Checkbox
                label={productName(p.name)}
                checked={props.value.includes(p.id)}
                onChange={(on) => toggle(p.id, productName(p.name), on)}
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
