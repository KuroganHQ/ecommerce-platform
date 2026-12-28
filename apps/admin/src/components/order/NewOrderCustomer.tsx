import { Button, Card, Checkbox, SelectField, TextField } from "@platform/ui";
import { createMemo, For, Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import type { Draft, Person, Place } from "../../lib/new-order.ts";
import { CustomerSearch } from "./OrderSearch.tsx";
import { countryName } from "./OrderSections.tsx";

type Group = "billing" | "delivery";

const needed = (value: string, tried: boolean) =>
  tried && !value.trim() ? t("newOrder.fill") : undefined;

function AddressFields(props: {
  place: Place;
  countries: readonly string[];
  tried: boolean;
  companyError?: string;
  countryError?: string;
  onChange: (change: Partial<Place>) => void;
}) {
  return (
    <div class="grid items-start gap-4 @lg:grid-cols-2">
      <For each={["name", "company", "street", "postal_code", "city"] as const}>
        {(key) => (
          <TextField
            class={key === "postal_code" || key === "city" ? "" : "@lg:col-span-2"}
            label={t(`fulfillment.${key}`)}
            autocomplete="off"
            maxLength={200}
            value={props.place[key]}
            onChange={(value) => props.onChange({ [key]: value })}
            error={key === "company" ? props.companyError : needed(props.place[key], props.tried)}
          />
        )}
      </For>
      <SelectField
        class="@lg:col-span-2"
        label={t("fulfillment.country")}
        value={props.place.country}
        options={[...new Set([...props.countries, props.place.country])]
          .filter(Boolean)
          .map((code) => ({ value: code, label: countryName(code) }))}
        onChange={(country) => props.onChange({ country })}
        error={props.countryError}
      />
    </div>
  );
}

export function CustomerCards(props: {
  draft: Draft;
  countries: readonly string[];
  tried: boolean;
  refused: (code: string) => string | undefined;
  phoneProblem: string | undefined;
  loading: boolean;
  onPick: (person: Person) => void;
  onType: (change: Partial<Draft>) => void;
  onChoose: (change: Partial<Draft>) => void;
  onAddress: (group: Group, change: Partial<Place>) => void;
}) {
  const home = createMemo(() => props.draft.billing.country);
  const numbers = createMemo(
    () =>
      [
        { key: "registration", code: "invalid_registration_number", name: "ico" },
        ...(home() === "SK"
          ? [{ key: "tax", code: "invalid_tax_number", name: "dic" } as const]
          : []),
        {
          key: "vat",
          code: "invalid_vat_number",
          name: home() === "SK" ? "sk_vat" : home() === "CZ" ? "cz_vat" : "vat",
        },
      ] as const,
  );
  return (
    <>
      <Card title={t("orders.customer")}>
        <div class="flex flex-col gap-5">
          <CustomerSearch onPick={props.onPick} />
          <Show when={props.loading}>
            <p role="status" class="text-sm text-muted-foreground">
              {t("common.loading")}
            </p>
          </Show>
          <Show when={props.draft.customer_id}>
            <div class="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm">
              <p>{t("newOrder.toAccount")}</p>
              <Button size="small" onClick={() => props.onChoose({ customer_id: null })}>
                {t("newOrder.asGuest")}
              </Button>
            </div>
          </Show>
          <div class="grid items-start gap-4 @lg:grid-cols-2">
            <TextField
              label={t("customers.email")}
              description={t("newOrder.emailHint")}
              type="email"
              autocomplete="off"
              value={props.draft.email}
              onChange={(email) => props.onType({ email })}
              error={props.refused("invalid_email") ?? needed(props.draft.email, props.tried)}
            />
            <TextField
              label={t("fulfillment.phone")}
              type="tel"
              autocomplete="off"
              value={props.draft.phone}
              onChange={(phone) => props.onType({ phone })}
              error={props.refused("invalid_phone") ?? props.phoneProblem}
            />
          </div>
        </div>
      </Card>
      <Card title={t("newOrder.address")}>
        <div class="flex flex-col gap-5">
          <AddressFields
            place={props.draft.billing}
            countries={props.countries}
            tried={props.tried}
            companyError={props.refused("company_name_required")}
            countryError={props.draft.elsewhere ? undefined : props.refused("ship_to_not_allowed")}
            onChange={(change) => props.onAddress("billing", change)}
          />
          <Checkbox
            label={t("newOrder.buying")}
            checked={props.draft.buying}
            onChange={(buying) => props.onType({ buying })}
          />
          <Show when={props.draft.buying}>
            <fieldset class="grid min-w-0 items-start gap-4 @lg:grid-cols-2">
              <legend class="sr-only">{t("newOrder.buying")}</legend>
              <For each={numbers()}>
                {(number) => (
                  <TextField
                    label={t(`orders.companyNumbers.${number.name}`)}
                    autocomplete="off"
                    value={props.draft[number.key]}
                    onChange={(value) => props.onType({ [number.key]: value })}
                    error={props.refused(number.code)}
                  />
                )}
              </For>
            </fieldset>
          </Show>
          <Checkbox
            label={t("newOrder.elsewhere")}
            checked={props.draft.elsewhere}
            onChange={(elsewhere) => props.onChoose({ elsewhere })}
          />
          <Show when={props.draft.elsewhere}>
            <fieldset class="min-w-0">
              <legend class="mb-3 text-sm font-semibold text-heading">
                {t("newOrder.delivery")}
              </legend>
              <AddressFields
                place={props.draft.delivery}
                countries={props.countries}
                tried={props.tried}
                countryError={props.refused("ship_to_not_allowed")}
                onChange={(change) => props.onAddress("delivery", change)}
              />
            </fieldset>
          </Show>
        </div>
      </Card>
    </>
  );
}
