import { Alert, Card, showToast, Toggle } from "@platform/ui";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { Show } from "solid-js";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { errorMessage, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";

type SignIn = Schemas["CustomerSignIn"];

export default function CustomerSignIn() {
  const qc = useQueryClient();
  const { can } = useMembership();
  const key = () => tenantKey("customer-sign-in");
  const signIn = createQuery(() => ({
    queryKey: key(),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/customer-sign-in", { params: { header: tenantHeader() } })),
  }));
  const change = createMutation(() => ({
    mutationFn: async (google_enabled: boolean) => {
      const cacheKey = key();
      const saved = await unwrap(
        api.PUT("/admin/v1/customer-sign-in", {
          params: { header: tenantHeader() },
          body: { google_enabled },
        }),
      );
      return { cacheKey, saved };
    },
    onSuccess: ({ cacheKey, saved }) => qc.setQueryData<SignIn>(cacheKey, saved),
    onError: (err) =>
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") }),
  }));

  return (
    <>
      <PageHeader title={t("nav.customerSignIn")} description={t("customerSignIn.description")} />
      <QueryState query={signIn}>
        {(data) => (
          <div class="flex max-w-2xl flex-col gap-6">
            <Show when={!data.google_available}>
              <Alert tone="info">{t("customerSignIn.notSetUp")}</Alert>
            </Show>
            <Show when={data.google_available && !can("admin")}>
              <Alert tone="info">{t("customerSignIn.adminOnly")}</Alert>
            </Show>
            <Card aria-label={t("customerSignIn.google")}>
              <Toggle
                label={t("customerSignIn.google")}
                description={t("customerSignIn.googleHint")}
                checked={data.google_available && data.google_enabled}
                disabled={!data.google_available || !can("admin") || change.isPending}
                onChange={(enabled) => change.mutate(enabled)}
              />
            </Card>
          </div>
        )}
      </QueryState>
    </>
  );
}
