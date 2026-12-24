import { SearchBox } from "@platform/ui";
import { createQuery } from "@tanstack/solid-query";
import { createSignal, For, type JSX } from "solid-js";
import { errorMessage, productName, t } from "../../i18n/index.ts";
import { api, tenantHeader, unwrap } from "../../lib/api.ts";
import { tenantKey } from "../../lib/me.ts";
import { type DraftLine, type Person, people } from "../../lib/new-order.ts";
import { settledText } from "../../lib/search-text.ts";
import { ProductThumb } from "../ProductThumb.tsx";

function Search<T>(props: {
  name: string;
  label: string;
  nothing: string;
  find: (q: string) => Promise<T[]>;
  row: (item: T) => JSX.Element;
  onPick: (item: T) => string;
}) {
  const [text, setText] = createSignal("");
  const [picked, setPicked] = createSignal("");
  const q = settledText(text);
  const wanted = () => q().length > 1 && text().trim().length > 1;
  const found = createQuery(() => ({
    queryKey: tenantKey(props.name, q()),
    queryFn: () => props.find(q()),
    enabled: wanted(),
  }));
  const rows = () => (wanted() ? (found.data ?? []) : []);
  let root: HTMLDivElement | undefined;
  const pick = (item: T) => {
    setPicked(props.onPick(item));
    setText("");
    root?.querySelector("input")?.focus();
  };
  return (
    <div ref={root} class="flex flex-col gap-2">
      <SearchBox
        label={props.label}
        placeholder={props.label}
        clearLabel={t("common.clearSearch")}
        value={text()}
        onChange={(value) => {
          setPicked("");
          setText(value);
        }}
      />
      <ul
        aria-label={props.label}
        class="max-h-72 divide-y divide-border overflow-y-auto rounded-md border border-border empty:hidden"
      >
        <For each={rows()}>
          {(item) => (
            <li>
              <button
                type="button"
                class="flex w-full items-center gap-3 px-3 py-2 text-left text-sm hover:bg-muted focus-visible:-outline-offset-2"
                onClick={() => pick(item)}
              >
                {props.row(item)}
              </button>
            </li>
          )}
        </For>
      </ul>
      <p role="status" class="text-sm text-muted-foreground empty:hidden">
        {!wanted()
          ? picked()
          : found.isPending
            ? t("common.loading")
            : found.isError
              ? errorMessage(found.error)
              : rows().length
                ? ""
                : props.nothing}
      </p>
    </div>
  );
}

export function ItemSearch(props: { onPick: (line: Omit<DraftLine, "quantity">) => void }) {
  return (
    <Search
      name="new-order-items"
      label={t("newOrder.findItem")}
      nothing={t("newOrder.noItem")}
      find={async (q) => {
        const page = await unwrap(
          api.GET("/admin/v1/inventory", {
            params: { header: tenantHeader(), query: { q, limit: 20 } },
          }),
        );
        return page.items.map((level) => ({
          stock: level.track && !level.allow_backorder ? level.available : null,
          line: {
            variant_id: level.variant_id,
            name: productName(level.name),
            variant: level.variant.map(productName).join(" / "),
            sku: level.sku,
            image: level.image ?? null,
          },
        }));
      }}
      row={({ line, stock }) => (
        <>
          <ProductThumb image={line.image} />
          <span class="min-w-0 flex-1">
            <span class="wrap-anywhere block font-semibold text-heading">
              {[line.name, line.variant].filter(Boolean).join(", ")}
            </span>
            <span class="block text-xs text-muted-foreground">
              <span class="font-mono">{line.sku}</span>
              {stock === null ? "" : ` · ${t("newOrder.stock", { count: Math.max(stock, 0) })}`}
            </span>
          </span>
        </>
      )}
      onPick={({ line }) => {
        props.onPick(line);
        return t("newOrder.added", { name: line.name });
      }}
    />
  );
}

export function CustomerSearch(props: { onPick: (person: Person) => void }) {
  return (
    <Search
      name="new-order-customers"
      label={t("newOrder.findCustomer")}
      nothing={t("newOrder.noCustomer")}
      find={async (q) => {
        const header = tenantHeader();
        const [accounts, orders] = await Promise.all([
          unwrap(api.GET("/admin/v1/customers", { params: { header, query: { q, limit: 10 } } })),
          unwrap(api.GET("/admin/v1/orders", { params: { header, query: { q, limit: 20 } } })),
        ]);
        return people(accounts.items, orders.items);
      }}
      row={(person) => (
        <span class="min-w-0">
          <span class="wrap-anywhere block font-semibold text-heading">
            {person.name || person.email}
          </span>
          <span class="wrap-anywhere block text-xs text-muted-foreground">
            {person.email} · {t(person.customer_id ? "newOrder.hasAccount" : "newOrder.guest")}
          </span>
        </span>
      )}
      onPick={(person) => {
        props.onPick(person);
        return "";
      }}
    />
  );
}
