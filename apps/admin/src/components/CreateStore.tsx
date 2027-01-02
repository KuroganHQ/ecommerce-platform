import { Alert, Button, Icon, labelClass, Radio, SelectField, TextField } from "@platform/ui";
import { useNavigate } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, For, on, onCleanup, Show } from "solid-js";
import { errorMessage, languageInText, locale, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, setTenantId, unwrap } from "../lib/api.ts";
import {
  type Answer,
  addressTyped,
  firstPage,
  guessCountry,
  MOVES,
  suggestedAddress,
} from "../lib/signup.ts";
import { countryName } from "../pages/TaxProfile.tsx";

const PAUSE_MS = 300;

const currencyName = (code: string) =>
  new Intl.DisplayNames([locale()], { type: "currency" }).of(code) ?? code;

export function CreateStore(props: { signup: Schemas["SignupStatus"] }) {
  const qc = useQueryClient();
  const navigate = useNavigate();
  const [name, setName] = createSignal("");
  const [typed, setTyped] = createSignal<string>();
  const [country, setCountry] = createSignal(
    guessCountry(navigator.languages, props.signup.countries),
  );
  const [answer, setAnswer] = createSignal<Answer>("no");
  const [asked, setAsked] = createSignal("");
  let addressInput: HTMLInputElement | undefined;

  const shown = () => typed() ?? suggestedAddress(name());
  const slug = () => shown().replace(/-+$/, "");
  const home = () => props.signup.countries.find((c) => c.country === country());
  const countries = () =>
    props.signup.countries
      .map((c) => ({ value: c.country, label: countryName(c.country) }))
      .sort((a, b) => a.label.localeCompare(b.label, locale()));

  createEffect(
    on(slug, (wanted) => {
      const timer = setTimeout(() => setAsked(wanted), PAUSE_MS);
      onCleanup(() => clearTimeout(timer));
    }),
  );
  const address = createQuery(() => ({
    queryKey: ["store-address", asked()],
    enabled: asked() !== "",
    retry: false,
    queryFn: () =>
      unwrap(api.GET("/admin/v1/stores/address", { params: { query: { slug: asked() } } })),
  }));

  const create = createMutation(() => ({
    mutationFn: async (slug: string) => {
      const from = answer();
      const store = await unwrap(
        api.POST("/admin/v1/stores", {
          body: {
            name: name().trim(),
            slug,
            country: country(),
            moving_from: from === "no" ? null : from,
          },
        }),
      );
      setTenantId(store.tenant_id);
      return firstPage(from);
    },
    onSuccess: async (page) => {
      navigate(page, { replace: true });
      await qc.invalidateQueries({ queryKey: ["me"] });
    },
    onError: (err) => {
      if (isTaken(err)) void qc.invalidateQueries({ queryKey: ["store-address"] });
    },
  }));
  const isTaken = (err: unknown) => err instanceof ApiError && err.code === "already_exists";

  const answered = () => slug() !== "" && asked() === slug();
  const free = () => answered() && address.data?.free === true;
  const problem = () => {
    if (!answered()) return undefined;
    if (address.data?.free === false) return t("signup.addressTaken");
    const refused = address.error instanceof ApiError && address.error.status === 422;
    return refused ? t("signup.addressRefused") : undefined;
  };
  const failure = () => {
    if (!create.error) return undefined;
    if (!isTaken(create.error)) return errorMessage(create.error);
    return create.variables === slug() ? t("signup.addressTaken") : undefined;
  };

  const submit = (e: SubmitEvent) => {
    e.preventDefault();
    if (problem()) addressInput?.focus();
    else if (!create.isPending) create.mutate(slug());
  };

  return (
    <form class="flex flex-col gap-5" onSubmit={submit}>
      <TextField
        label={t("signup.storeName")}
        value={name()}
        onChange={setName}
        maxLength={200}
        autocomplete="organization"
        required
      />
      <div class="flex flex-col gap-2">
        <TextField
          ref={(el) => {
            addressInput = el;
          }}
          label={t("signup.storeSlug")}
          description={slug() ? undefined : t("signup.storeSlugHint")}
          error={problem()}
          value={shown()}
          onChange={(v) => setTyped(addressTyped(v))}
          autocomplete="off"
          maxLength={63}
          required
        />
        <p role="status" class="text-sm text-muted-foreground" classList={{ "sr-only": !slug() }}>
          <Show when={slug()}>
            <span class="font-semibold wrap-anywhere text-heading">
              {slug()}.{props.signup.shop_domain}
            </span>
            <Show when={free()}>
              <span class="flex items-center gap-1.5 text-success-700">
                <Icon name="check-circle" size={16} class="shrink-0" />
                {t("signup.addressFree")}
              </span>
            </Show>
            <Show when={problem()}>{(text) => <span class="sr-only"> {text()}</span>}</Show>
          </Show>
        </p>
      </div>
      <SelectField
        label={t("signup.country")}
        description={
          home()
            ? t("signup.countryGives", {
                currency: currencyName(home()?.currency ?? ""),
                language: languageInText(home()?.locale ?? ""),
              })
            : t("signup.countryHint")
        }
        value={country()}
        options={
          country()
            ? countries()
            : [{ value: "", label: t("signup.countryChoose") }, ...countries()]
        }
        onChange={setCountry}
        autocomplete="country"
        required
      />
      <fieldset class="flex flex-col gap-2">
        <legend class={`mb-2 ${labelClass}`}>{t("signup.haveShop")}</legend>
        <For each={["no", ...MOVES] as const}>
          {(from) => (
            <Radio
              name="have-shop"
              label={t(`signup.from.${from}`)}
              checked={answer() === from}
              onChange={() => setAnswer(from)}
            />
          )}
        </For>
      </fieldset>
      <Show when={failure()}>{(text) => <Alert tone="error">{text()}</Alert>}</Show>
      <Button type="submit" variant="confirm" block loading={create.isPending}>
        {t("signup.createStore")}
      </Button>
    </form>
  );
}
