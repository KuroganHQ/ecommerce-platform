import { Button, showToast } from "@platform/ui";
import { createSignal } from "solid-js";
import { errorMessage, plural, t } from "../../i18n/index.ts";
import { api, tenantHeader, unwrap } from "../../lib/api.ts";
import type { OrderFilter } from "../../lib/order-filter.ts";
import { download } from "../../lib/portability.ts";

export function OrderExport(props: { filter: OrderFilter; total: number; selected: string[] }) {
  const [busy, setBusy] = createSignal(false);
  const save = async () => {
    setBusy(true);
    try {
      const csv = await unwrap(
        api.POST("/admin/v1/orders/export", {
          params: { header: tenantHeader() },
          body: props.selected.length ? { ids: props.selected } : { filter: props.filter },
          parseAs: "blob",
        }),
      );
      download(csv, "text/csv;charset=utf-8", "orders.csv");
    } catch (err) {
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });
    } finally {
      setBusy(false);
    }
  };
  return (
    <Button size="small" icon="export" loading={busy()} onClick={() => void save()}>
      {props.selected.length
        ? plural("orders.exportSelected", props.selected.length)
        : plural("orders.export", props.total)}
    </Button>
  );
}
