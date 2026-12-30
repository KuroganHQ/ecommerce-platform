import { useQueryClient } from "@tanstack/solid-query";
import { Show } from "solid-js";
import { PageHeader } from "../components/Page.tsx";
import { SectionEditor } from "../components/sections/SectionEditor.tsx";
import { t } from "../i18n/index.ts";
import { api, type Schemas, submission, tenantHeader, tenantId, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";
import type { SectionDocument } from "../lib/section-document.ts";

export default function HomePage() {
  return (
    <>
      <PageHeader title={t("homePage.pageTitle")} description={t("homePage.intro")} />
      <Show when={tenantId()} keyed>
        {(_shop) => <SectionEditor doc={useHomeDocument()} />}
      </Show>
    </>
  );
}

function useHomeDocument(): SectionDocument {
  const params = { header: tenantHeader() };
  const testsKey = tenantKey("experiments");
  const comparedKeys = [tenantKey("experiment"), tenantKey("home-live")];
  const qc = useQueryClient();
  const creation = submission();
  return {
    name: "home",
    read: () => unwrap(api.GET("/admin/v1/home", { params })),
    save: async (body) => (await unwrap(api.PUT("/admin/v1/home/draft", { params, body }))).id,
    discard: () => unwrap(api.DELETE("/admin/v1/home/draft", { params })),
    publish: (draft) => unwrap(api.POST("/admin/v1/home/publish", { params, body: { draft } })),
    versions: async () => (await unwrap(api.GET("/admin/v1/home/versions", { params }))).items,
    restore: (id) =>
      unwrap(
        api.POST("/admin/v1/home/versions/{id}/restore", { params: { ...params, path: { id } } }),
      ),
    preview: async (body) =>
      (await unwrap(api.POST("/admin/v1/home/preview", { params, body }))).url,
    test: async (draft) => {
      const body: Schemas["NewExperiment"] = { name: "home", change: { kind: "home", draft } };
      const header = { ...creation.header(body), ...params.header };
      const { id } = await unwrap(api.POST("/admin/v1/experiments", { params: { header }, body }));
      creation.done();
      await qc.invalidateQueries({ queryKey: testsKey });
      return id;
    },
    liveChanged: () => {
      for (const queryKey of comparedKeys) void qc.invalidateQueries({ queryKey });
    },
  };
}
