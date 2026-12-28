import {
  Alert,
  Badge,
  Button,
  Card,
  Checkbox,
  PermissionDenied,
  SegmentedControl,
  SelectField,
  showToast,
  TextField,
} from "@platform/ui";
import { createMutation, createQuery } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { errorMessage, t } from "../i18n/index.ts";
import { ApiError, api, queryClient, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { likelyMarket, PRIVACY_TEXTS, programme, siteName } from "../lib/heureka.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { useMarkets } from "../lib/queries.ts";

type Account = Schemas["HeurekaAccount"];
const LANGUAGES: Record<string, string> = { cs: "Čeština", sk: "Slovenčina", en: "English" };

function saveError(err: unknown): string {
  if (err instanceof ApiError) {
    if (err.code === "invalid_heureka_key") return t("heureka.keyInvalid");
    if (err.code === "heureka_key_missing") return t("heureka.keyMissing");
    if (err.code === "heureka_market_taken") return t("heureka.marketTaken");
  }
  return errorMessage(err);
}

function AccountCard(props: { account: Account; markets: Schemas["Market"][] }) {
  const country = props.account.country;
  const site = siteName(country);
  const stored = () => props.account.market_id != null;
  const [key, setKey] = createSignal("");
  const [market, setMarket] = createSignal(
    props.account.market_id ?? likelyMarket(country, props.markets),
  );
  const [enabled, setEnabled] = createSignal(props.account.enabled);
  const [error, setError] = createSignal<string>();
  const [language, setLanguage] = createSignal(Object.keys(PRIVACY_TEXTS[country])[0] ?? "en");
  const paragraph = () => PRIVACY_TEXTS[country][language()] ?? "";

  const save = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.PUT("/admin/v1/heureka/{country}", {
          params: { header: tenantHeader(), path: { country } },
          body: { key: key().trim() || null, market_id: market(), enabled: enabled() },
        }),
      ),
    onSuccess: async () => {
      setKey("");
      setError(undefined);
      await queryClient.invalidateQueries({ queryKey: tenantKey("heureka") });
      showToast({ title: t("heureka.saved", { site }), closeLabel: t("common.close") });
    },
    onError: (err) => setError(saveError(err)),
  }));

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(paragraph());
      showToast({ title: t("heureka.copied"), closeLabel: t("common.close") });
    } catch (err) {
      setError(errorMessage(err));
    }
  };

  return (
    <Card
      labelledBy={`heureka-${country}`}
      title={site}
      description={programme(country)}
      actions={
        <Badge tone={props.account.enabled ? "success" : "neutral"}>
          {t(props.account.enabled ? "heureka.on" : "heureka.off")}
        </Badge>
      }
    >
      <form
        class="flex flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          if (!stored() && !key().trim()) return setError(t("heureka.keyMissing"));
          save.mutate();
        }}
      >
        <Show when={error()}>
          <Alert tone="error">{error()}</Alert>
        </Show>
        <TextField
          label={t("heureka.key")}
          description={t(stored() ? "heureka.keyStored" : "heureka.keyHelp", { site })}
          type="password"
          autocomplete="off"
          inputClass="figures"
          maxLength={64}
          value={key()}
          onChange={setKey}
        />
        <SelectField
          label={t("heureka.market")}
          value={market()}
          options={props.markets.map((m) => ({ value: m.id, label: m.name }))}
          onChange={setMarket}
        />
        <Checkbox
          label={t("heureka.enable")}
          description={t("heureka.enableHelp")}
          checked={enabled()}
          onChange={setEnabled}
        />
        <div>
          <Button type="submit" loading={save.isPending}>
            {t("common.save")}
            <span class="sr-only">: {site}</span>
          </Button>
        </div>
      </form>
      <section
        class="mt-6 flex flex-col gap-3 border-t border-border pt-4"
        aria-labelledby={`heureka-privacy-${country}`}
      >
        <h3 id={`heureka-privacy-${country}`} class="font-semibold text-heading">
          {t("heureka.privacy")}
        </h3>
        <p class="text-sm text-muted-foreground">{t("heureka.privacyHelp")}</p>
        <div class="flex flex-wrap items-center justify-between gap-2">
          <SegmentedControl
            label={t("heureka.language")}
            value={language()}
            options={Object.keys(PRIVACY_TEXTS[country]).map((l) => ({
              value: l,
              label: LANGUAGES[l] ?? l,
            }))}
            onChange={setLanguage}
          />
          <Button size="small" icon="copy" onClick={() => void copy()}>
            {t("heureka.copy")}
            <span class="sr-only">: {site}</span>
          </Button>
        </div>
        <p
          lang={language()}
          class="rounded-md bg-subtle p-3 text-sm break-words"
          data-privacy={country}
        >
          {paragraph()}
        </p>
      </section>
    </Card>
  );
}

export default function Heureka() {
  const { can } = useMembership();
  const markets = useMarkets();
  const query = createQuery(() => ({
    queryKey: tenantKey("heureka"),
    queryFn: () => unwrap(api.GET("/admin/v1/heureka", { params: { header: tenantHeader() } })),
    enabled: can("admin"),
  }));
  return (
    <Show
      when={can("admin")}
      fallback={
        <>
          <PageHeader title={t("heureka.title")} />
          <PermissionDenied
            title={t("common.forbiddenTitle")}
            description={t("common.forbiddenDesc")}
          />
        </>
      }
    >
      <PageHeader title={t("heureka.title")} description={t("heureka.lead")} />
      <Alert tone="info" class="mb-4" title={t("heureka.beforeTitle")}>
        <ul class="list-disc pl-5">
          <li>{t("heureka.beforeContract")}</li>
          <li>{t("heureka.beforeFeed")}</li>
          <li>{t("heureka.beforeUntried")}</li>
          <li>{t("heureka.beforeReviews")}</li>
          <li>{t("heureka.beforeObjections")}</li>
        </ul>
      </Alert>
      <QueryState query={query}>
        {(data) => (
          <QueryState query={markets}>
            {(all) => (
              <div class="grid grid-cols-[minmax(0,1fr)] gap-4 @4xl:grid-cols-2 @4xl:items-start">
                <For each={data.items.map((a) => a.country)}>
                  {(country) => (
                    <Show when={data.items.find((a) => a.country === country)}>
                      {(account) => <AccountCard account={account()} markets={all.items} />}
                    </Show>
                  )}
                </For>
              </div>
            )}
          </QueryState>
        )}
      </QueryState>
    </Show>
  );
}
