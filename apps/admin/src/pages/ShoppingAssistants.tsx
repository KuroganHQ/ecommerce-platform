import { Alert, Button, Card, showToast, Toggle } from "@platform/ui";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { For, Show } from "solid-js";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { errorMessage, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";

type Access = Schemas["AssistantAccess"];

export default function ShoppingAssistants() {
  const qc = useQueryClient();
  const { can } = useMembership();
  const key = () => tenantKey("assistant-access");
  const access = createQuery(() => ({
    queryKey: key(),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/assistant-access", { params: { header: tenantHeader() } })),
  }));
  const toast = (title: string, tone?: "error") =>
    showToast({ title, tone, closeLabel: t("common.close") });
  const change = createMutation(() => ({
    mutationFn: async (enabled: boolean) => {
      const cacheKey = key();
      const saved = await unwrap(
        api.PUT("/admin/v1/assistant-access", {
          params: { header: tenantHeader() },
          body: { enabled },
        }),
      );
      return { cacheKey, saved };
    },
    onSuccess: ({ cacheKey, saved }) => qc.setQueryData<Access>(cacheKey, saved),
    onError: (err) => toast(errorMessage(err), "error"),
  }));
  const copy = (url: string) =>
    navigator.clipboard.writeText(url).then(
      () => toast(t("shoppingAssistants.copied")),
      () => toast(t("shoppingAssistants.copyFailed"), "error"),
    );

  return (
    <>
      <PageHeader
        title={t("nav.shoppingAssistants")}
        description={t("shoppingAssistants.description")}
      />
      <QueryState query={access}>
        {(data) => (
          <div class="flex max-w-2xl flex-col gap-6">
            <Show when={!can("admin")}>
              <Alert tone="info">{t("shoppingAssistants.adminOnly")}</Alert>
            </Show>
            <Card aria-label={t("shoppingAssistants.allow")}>
              <Toggle
                label={t("shoppingAssistants.allow")}
                description={t("shoppingAssistants.allowHint")}
                checked={data.enabled}
                disabled={!can("admin") || change.isPending}
                onChange={(enabled) => change.mutate(enabled)}
              />
            </Card>
            <Show when={data.enabled}>
              <Card
                title={t("shoppingAssistants.address")}
                description={t("shoppingAssistants.addressHint")}
                labelledBy="assistant-address"
              >
                <div class="flex flex-col gap-4">
                  <Show when={!data.published}>
                    <Alert tone="info">{t("shoppingAssistants.notPublished")}</Alert>
                  </Show>
                  <dl class="flex flex-col gap-4">
                    <For each={data.addresses}>
                      {(a) => {
                        const label = `${a.market} (${a.locale})`;
                        return (
                          <div>
                            <dt class="text-sm font-semibold text-heading">{label}</dt>
                            <dd class="flex items-center gap-2">
                              <span class="min-w-0 flex-1 font-mono text-sm wrap-anywhere">
                                {a.url}
                              </span>
                              <Button
                                iconOnly
                                category="tertiary"
                                icon="copy"
                                aria-label={`${t("shoppingAssistants.copy")}: ${label}`}
                                onClick={() => copy(a.url)}
                              />
                            </dd>
                          </div>
                        );
                      }}
                    </For>
                  </dl>
                </div>
              </Card>
              <Card title={t("shoppingAssistants.try")} labelledBy="assistant-try">
                <ol class="flex list-decimal flex-col gap-2 pl-5">
                  <li>{t("shoppingAssistants.tryCopy")}</li>
                  <li>{t("shoppingAssistants.tryConnect")}</li>
                  <li>{t("shoppingAssistants.tryAsk")}</li>
                </ol>
                <p class="mt-4 text-sm text-muted-foreground">{t("shoppingAssistants.tryNote")}</p>
              </Card>
            </Show>
          </div>
        )}
      </QueryState>
    </>
  );
}
