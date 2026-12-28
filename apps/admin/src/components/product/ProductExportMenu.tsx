import { buttonClass, Icon, Menu } from "@platform/ui";
import { useNavigate } from "@solidjs/router";
import { locale, plural, t } from "../../i18n/index.ts";
import { api, tenantHeader } from "../../lib/api.ts";
import { createListExport } from "../../lib/list-export.ts";
import type { ProductFilter } from "../../lib/product-filter.ts";

export function ProductExportMenu(props: {
  filter: ProductFilter;
  total: number;
  selected: string[];
}) {
  const navigate = useNavigate();
  const file = createListExport(
    () =>
      api.POST("/admin/v1/products/export", {
        params: { header: tenantHeader() },
        body: {
          locale: locale(),
          filter: props.filter,
          ...(props.selected.length && { ids: props.selected }),
        },
        parseAs: "blob",
      }),
    "products.csv",
  );
  return (
    <Menu
      triggerLabel={t("products.export")}
      triggerClass={buttonClass()}
      trigger={
        <>
          <Icon name="export" />
          <span class="max-md:sr-only">{t("products.export")}</span>
        </>
      }
      items={[
        {
          label: props.selected.length
            ? plural("products.exportChosen", props.selected.length)
            : plural("products.exportToRead", props.total),
          icon: "download",
          disabled: file.busy() || !props.total,
          onSelect: () => void file.save(),
        },
        {
          label: t("products.exportToImport"),
          icon: "pencil",
          onSelect: () => navigate("/data/imports?kind=products"),
        },
      ]}
    />
  );
}
