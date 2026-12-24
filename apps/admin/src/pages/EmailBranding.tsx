import { Alert, Button, Card, SelectField, showToast, TextField } from "@platform/ui";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, For, Show } from "solid-js";
import { assetsQuery, ContentAsset } from "../components/ContentAsset.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { SaveBar } from "../components/SaveBar.tsx";
import { errorMessage, LOCALES, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { mediaUrl } from "../lib/config.ts";
import { emailName } from "../lib/emails.ts";
import { tenantKey, useMembership } from "../lib/me.ts";

type TemplateText = Schemas["TemplateText"];
/** Templates whose texts may also use `{number}` (the order number). */
const ORDER_TEMPLATES = new Set(["order_confirmation", "payment_reminder"]);

const toastError = (err: unknown) =>
  showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });

const useBranding = () =>
  createQuery(() => ({
    queryKey: tenantKey("email-branding"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/email-branding", { params: { header: tenantHeader() } })),
  }));

function Logo(props: {
  admin: boolean;
  chosen: string | undefined;
  onChoose: (asset: string | undefined) => void;
}) {
  const qc = useQueryClient();
  const branding = useBranding();
  const current = () => props.chosen ?? branding.data?.logo_asset_id ?? "";
  const save = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.PUT("/admin/v1/email-branding", {
          params: { header: tenantHeader() },
          body: { logo_asset_id: current() || null },
        }),
      ),
    onSuccess: (saved) => {
      qc.setQueryData(tenantKey("email-branding"), saved);
      props.onChoose(undefined);
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
    },
    onError: toastError,
  }));
  return (
    <Card labelledBy="email-logo" title={t("emails.logo")} description={t("emails.logoDesc")}>
      <QueryState query={branding}>
        {() => (
          <form
            class="flex flex-col gap-5"
            onSubmit={(e) => {
              e.preventDefault();
              save.mutate();
            }}
          >
            <ContentAsset
              label={t("emails.logoImage")}
              value={current()}
              onChange={props.onChoose}
            />
            <Show when={props.admin}>
              <div class="border-t border-border pt-4">
                <Button type="submit" variant="confirm" loading={save.isPending}>
                  {t("emails.saveLogo")}
                </Button>
              </div>
            </Show>
          </form>
        )}
      </QueryState>
    </Card>
  );
}

function Texts(props: { admin: boolean; logo: string | undefined }) {
  const qc = useQueryClient();
  const branding = useBranding();
  const assets = createQuery(assetsQuery);
  const logo = () => {
    const id = props.logo ?? branding.data?.logo_asset_id;
    return assets.data?.items.find((a) => a.id === id)?.variants[0]?.key;
  };
  const texts = createQuery(() => ({
    queryKey: tenantKey("email-templates"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/email-templates", { params: { header: tenantHeader() } })),
  }));
  const [template, setTemplate] = createSignal<string>("order_confirmation");
  const [locale, setLocale] = createSignal<string>("cs");
  const [subject, setSubject] = createSignal("");
  const [intro, setIntro] = createSignal("");
  const item = (): TemplateText | undefined =>
    texts.data?.items.find((x) => x.template === template() && x.locale === locale());
  const templates = () => [...new Set(texts.data?.items.map((x) => x.template) ?? [])];

  const { current } = useMembership();
  const filled = (own: string, usual: string | undefined) =>
    (own.trim() || (usual ?? ""))
      .replaceAll("{shop}", current()?.name ?? "")
      .replaceAll("{number}", "100171");

  // Load the chosen template's texts whenever the choice (or the saved data) changes.
  createEffect(() => {
    const it = item();
    setSubject(it?.subject ?? "");
    setIntro(it?.intro ?? "");
  });

  const save = createMutation(() => ({
    mutationFn: (body: { template: string; locale: string; input: Schemas["TemplateTextInput"] }) =>
      unwrap(
        api.PUT("/admin/v1/email-templates/{template}/{locale}", {
          params: {
            header: tenantHeader(),
            path: { template: body.template, locale: body.locale },
          },
          body: body.input,
        }),
      ),
    onSuccess: (saved) => {
      qc.setQueryData(tenantKey("email-templates"), {
        items: (texts.data?.items ?? []).map((x) =>
          x.template === saved.template && x.locale === saved.locale ? saved : x,
        ),
      });
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
    },
    onError: toastError,
  }));

  const fields: Partial<Record<"subject" | "intro", HTMLDivElement>> = {};
  const insert = (field: "subject" | "intro", piece: string) => {
    const input = fields[field]?.querySelector<HTMLInputElement | HTMLTextAreaElement>(
      "input, textarea",
    );
    if (!input) return;
    input.focus();
    input.setRangeText(
      piece,
      input.selectionStart ?? input.value.length,
      input.selectionEnd ?? input.value.length,
      "end",
    );
    input.dispatchEvent(new InputEvent("input", { bubbles: true }));
  };
  const Insert = (p: { into: "subject" | "intro"; label: string }) => (
    <Show when={props.admin}>
      <div class="mt-2 flex flex-wrap gap-2">
        <For
          each={ORDER_TEMPLATES.has(template()) ? (["shop", "number"] as const) : ["shop" as const]}
        >
          {(piece) => (
            <Button size="small" onClick={() => insert(p.into, `{${piece}}`)}>
              {t(`emails.insert_${piece}`)}
              <span class="sr-only">: {p.label}</span>
            </Button>
          )}
        </For>
      </div>
    </Show>
  );

  return (
    <QueryState query={texts}>
      {() => (
        <form
          class="flex min-w-0 flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            save.mutate({
              template: template(),
              locale: locale(),
              input: { subject: subject().trim() || null, intro: intro().trim() || null },
            });
          }}
        >
          <Card
            labelledBy="email-texts"
            title={t("emails.texts")}
            description={t("emails.textsDesc")}
          >
            <div class="flex flex-col gap-5">
              <div class="grid gap-5 sm:grid-cols-2">
                <SelectField
                  label={t("emails.templateSelect")}
                  value={template()}
                  options={templates().map((x) => ({ value: x, label: emailName(x) }))}
                  onChange={setTemplate}
                />
                <SelectField
                  label={t("marketing.language")}
                  value={locale()}
                  options={LOCALES.map((l) => ({ value: l, label: t(`common.locale_${l}`) }))}
                  onChange={setLocale}
                />
              </div>
              <p class="-mt-2 text-sm text-muted-foreground">
                {ORDER_TEMPLATES.has(template())
                  ? t("emails.placeholdersOrder")
                  : t("emails.placeholders")}
              </p>
              <div
                ref={(el) => {
                  fields.subject = el;
                }}
              >
                <TextField
                  label={t("emails.subject")}
                  value={subject()}
                  onChange={setSubject}
                  placeholder={item()?.default_subject}
                  maxLength={200}
                  disabled={!props.admin}
                />
                <Insert into="subject" label={t("emails.subject")} />
              </div>
              <div
                ref={(el) => {
                  fields.intro = el;
                }}
              >
                <TextField
                  label={t("emails.intro")}
                  multiline
                  rows={6}
                  inputClass="min-h-24 field-sizing-content"
                  value={intro()}
                  onChange={setIntro}
                  placeholder={item()?.default_intro}
                  maxLength={1000}
                  disabled={!props.admin}
                />
                <Insert into="intro" label={t("emails.intro")} />
              </div>
              <section
                aria-labelledby="email-example"
                class="flex flex-col gap-1 rounded-md border border-border bg-subtle p-4 text-sm"
              >
                <h3 id="email-example" class="text-xs text-muted-foreground">
                  {t("emails.example")}
                </h3>
                <Show
                  when={logo()}
                  fallback={
                    <p class="py-1 text-base font-semibold text-heading">{current()?.name}</p>
                  }
                >
                  {(key) => (
                    <img
                      src={mediaUrl(key())}
                      alt={t("emails.logo")}
                      class="my-1 max-h-16 max-w-48 self-start object-contain"
                    />
                  )}
                </Show>
                <p class="font-semibold wrap-anywhere text-heading">
                  {filled(subject(), item()?.default_subject)}
                </p>
                <p class="wrap-anywhere whitespace-pre-line">
                  {filled(intro(), item()?.default_intro)}
                </p>
              </section>
            </div>
          </Card>
          <Show when={props.admin}>
            <SaveBar>
              <Button type="submit" variant="confirm" loading={save.isPending}>
                {t("emails.saveTexts")}
              </Button>
            </SaveBar>
          </Show>
        </form>
      )}
    </QueryState>
  );
}

/** Email branding (WP18): the logo on top of every email and the editable email texts. */
export default function EmailBranding() {
  const { can } = useMembership();
  const [logo, setLogo] = createSignal<string>();
  return (
    <>
      <PageHeader title={t("emails.branding")} description={t("emails.brandingDesc")} />
      <Show when={!can("admin")}>
        <Alert tone="info" class="mb-4 max-w-2xl">
          {t("emails.adminOnly")}
        </Alert>
      </Show>
      <div class="grid items-start gap-4 @5xl:grid-cols-[3fr_2fr]">
        <Texts admin={can("admin")} logo={logo()} />
        <Logo admin={can("admin")} chosen={logo()} onChoose={setLogo} />
      </div>
    </>
  );
}
