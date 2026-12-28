import { locale, plural } from "../../i18n/index.ts";
import { api, tenantHeader } from "../../lib/api.ts";
import { createListExport } from "../../lib/list-export.ts";
import type { LevelFilter } from "../../lib/product-filter.ts";
import { ExportButton } from "../ExportButton.tsx";

export function StockExport(props: { filter: LevelFilter; total: number; selected: string[] }) {
  const file = createListExport(
    () =>
      api.POST("/admin/v1/inventory/export", {
        params: { header: tenantHeader() },
        body: {
          locale: locale(),
          filter: props.filter,
          ...(props.selected.length && { ids: props.selected }),
        },
        parseAs: "blob",
      }),
    "stock.csv",
  );
  return (
    <ExportButton
      name={
        props.selected.length
          ? plural("inventory.exportSelected", props.selected.length)
          : plural("inventory.export", props.total)
      }
      disabled={!props.total}
      busy={file.busy()}
      onClick={() => void file.save()}
    />
  );
}
