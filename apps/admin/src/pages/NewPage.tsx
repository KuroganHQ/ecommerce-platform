import { Alert, Button, Card, TextField } from "@platform/ui";
import { useNavigate } from "@solidjs/router";
import { createMutation, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { PageHeader } from "../components/Page.tsx";
import { SaveBar } from "../components/SaveBar.tsx";
import { languageInText, t } from "../i18n/index.ts";
import { api, type Schemas, submission, unwrap } from "../lib/api.ts";
import { refusal } from "../lib/content-api.ts";
import { tenantKey } from "../lib/me.ts";
import { CONTENT_LOCALES } from "../lib/product-form.ts";
import { useMarkets } from "../lib/queries.ts";

const TEMPLATES: Schemas["PageTemplate"][] = ["about", "contact", "landing", "empty"];

const TITLES = {
  about: { cs: "O nás", sk: "O nás", en: "About us" },
  contact: { cs: "Kontakt", sk: "Kontakt", en: "Contact" },
  landing: { cs: "Nová nabídka", sk: "Nová ponuka", en: "New offer" },
  empty: { cs: "", sk: "", en: "" },
};

export default function NewPage() {
  const navigate = useNavigate();
  const qc = useQueryClient();
  const markets = useMarkets();
  const [template, setTemplate] = createSignal<Schemas["PageTemplate"]>("about");
  const [typed, setTyped] = createSignal<string>();
  const language = () => {
    const all = markets.data?.items ?? [];
    return (all.find((m) => m.is_default) ?? all[0])?.default_locale ?? "cs";
  };
  const named = () => {
    const known = CONTENT_LOCALES.find((l) => l === language());
    return known ? TITLES[template()][known] : "";
  };
  const title = () => typed() ?? named();
  const creation = submission();
  const create = createMutation(() => ({
    mutationFn: async () => {
      const body = { template: template(), title: title().trim() };
      const params = { header: creation.header(body) };
      return unwrap(api.POST("/admin/v1/pages/from-template", { params, body }));
    },
    onSuccess: (page) => {
      creation.done();
      void qc.invalidateQueries({ queryKey: tenantKey("content-pages") });
      navigate(`/content/pages/${page.id}`, { replace: true });
    },
  }));
  return (
    <>
      <PageHeader
        title={t("content.newPage")}
        description={t("newPage.lead")}
        back={{ href: "/content/pages", label: t("content.pages") }}
      />
      <form
        class="flex max-w-3xl flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          if (title().trim()) create.mutate();
        }}
      >
        <Show when={create.error}>{(e) => <Alert tone="error">{refusal(e())}</Alert>}</Show>
        <fieldset class="min-w-0">
          <legend class="mb-2 text-sm font-semibold text-heading">{t("newPage.start")}</legend>
          <div class="grid gap-3 @2xl:grid-cols-2">
            <For each={TEMPLATES}>
              {(own) => (
                <label class="flex cursor-pointer items-start gap-3 rounded-lg border border-border bg-card p-4 has-checked:border-primary has-checked:ring-1 has-checked:ring-primary has-focus-visible:outline-2 has-focus-visible:outline-offset-2">
                  <input
                    type="radio"
                    name="template"
                    class="mt-1 size-4 shrink-0 accent-primary"
                    checked={template() === own}
                    onChange={() => setTemplate(own)}
                  />
                  <span class="min-w-0">
                    <span class="block font-semibold text-heading">{t(`newPage.${own}`)}</span>
                    <span class="block text-sm text-muted-foreground">
                      {t(`newPage.${own}Text`)}
                    </span>
                  </span>
                </label>
              )}
            </For>
          </div>
        </fieldset>
        <Card>
          <TextField
            label={t("content.title")}
            description={t("newPage.titleHint", { language: languageInText(language()) })}
            required
            maxLength={200}
            value={title()}
            onChange={setTyped}
          />
        </Card>
        <SaveBar>
          <Button
            type="submit"
            variant="confirm"
            loading={create.isPending}
            disabled={!title().trim()}
          >
            {t("newPage.create")}
          </Button>
          <p class="min-w-0 text-sm text-muted-foreground">{t("newPage.onlyYou")}</p>
        </SaveBar>
      </form>
    </>
  );
}
