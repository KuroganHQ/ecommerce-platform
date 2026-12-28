import { api, tenantHeader, unwrap } from "./api.ts";
import { tenantKey } from "./me.ts";

export const brandQuery = () => ({
  queryKey: tenantKey("brand"),
  queryFn: () => unwrap(api.GET("/admin/v1/brand", { params: { header: tenantHeader() } })),
});
