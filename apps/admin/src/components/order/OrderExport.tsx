import { showToast } from "@platform/ui";
import { createSignal } from "solid-js";
import { errorMessage, locale, plural, t } from "../../i18n/index.ts";
import { api, tenantHeader, unwrap } from "../../lib/api.ts";
import type { OrderFilter } from "../../lib/order-filter.ts";
import { download } from "../../lib/portability.ts";
import { ExportButton } from "../ExportButton.tsx";

export function OrderExport(props: { filter: OrderFilter; total: number; selected: string[] }) {
  const [busy, setBusy] = createSignal(false);
  const save = async () => {
    setBusy(true);
    try {
      const answer = api.POST("/admin/v1/orders/export", {
        params: { header: tenantHeader() },
        body: {
          locale: locale(),
          orders: props.selected.length ? { ids: props.selected } : { filter: props.filter },
        },
        parseAs: "blob",
      });
      const csv = await unwrap(answer);
      const name = (await answer).response.headers.get("content-disposition");
      download(csv, "text/csv;charset=utf-8", name?.match(/filename="(.+)"/)?.[1] ?? "orders.csv");
    } catch (err) {
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });
    } finally {
      setBusy(false);
    }
  };
  return (
    <ExportButton
      name={
        props.selected.length
          ? plural("orders.exportSelected", props.selected.length)
          : plural("orders.export", props.total)
      }
      disabled={!props.total}
      busy={busy()}
      onClick={() => void save()}
    />
  );
}
