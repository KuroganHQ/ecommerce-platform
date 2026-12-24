import { Button, Card, Checkbox, SelectField, TextField } from "@platform/ui";
import { createMemo, For, Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import {
  companyNamed,
  companyNumbered,
  type Draft,
  type Person,
  type Place,
} from "../../lib/new-order.ts";
import { CustomerSearch } from "./OrderSearch.tsx";
import { countryName } from "./OrderSections.tsx";

type Group = "billing" | "delivery";
type Refused = (...codes: string[]) => string | undefined;

function AddressFields(props: {
  place: Place;
  countries: readonly string[];
  tried: boolean;
  companyError?: string;
  countryError?: string;
  onChange: (change: Partial<Place>) => void;
}) {
  const needed = (value: string) => props.tried && !value.trim() && t("newOrder.fill");
  return (
    <div class="grid items-start gap-4 @lg:grid-cols-2">
      <For each={["name", "company", "street", "postal_code", "city"] as const}>
        {(key) => (
          <TextField
            class={key === "postal_code" || key === "city" ? "" : "@lg:col-span-2"}
            label={t(`newOrder.address.${key}`)}
            autocomplete="off"
            maxLength={200}
            value={props.place[key]}
            onChange={(value) => props.onChange({ [key]: value })}
            error={key === "company" ? props.companyError : needed(props.place[key])}
          />
        )}
      </For>
      <SelectField
        class="@lg:col-span-2"
        label={t("newOrder.address.country")}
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
  refused: Refused;
  onPick: (person: Person) => void;
  onType: (change: Partial<Draft>) => void;
  onChoose: (change: Partial<Draft>) => void;
  onAddress: (group: Group, change: Partial<Place>) => void;
}) {
  const slovak = createMemo(() => props.draft.billing.country === "SK");
  const numbers = createMemo(
    () =>
      [
        {
          key: "registration",
          code: "invalid_registration_number",
          label: "newOrder.registration",
        },
        ...(slovak()
          ? [{ key: "tax", code: "invalid_tax_number", label: "newOrder.tax" } as const]
          : []),
        { key: "vat", code: "invalid_vat_number", label: "newOrder.vat" },
      ] as const,
  );
  return (
    <>
      <Card title={t("newOrder.customer")}>
        <div class="flex flex-col gap-5">
          <CustomerSearch onPick={props.onPick} />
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
              label={t("newOrder.email")}
              description={t("newOrder.emailHint")}
              type="email"
              autocomplete="off"
              value={props.draft.email}
              onChange={(email) => props.onType({ email })}
              error={
                props.refused("invalid_email") ??
                (props.tried && !/^\S+@\S+\.\S+$/.test(props.draft.email.trim())
                  ? t("errors.invalid_email")
                  : undefined)
              }
            />
            <TextField
              label={t("newOrder.phone")}
              type="tel"
              autocomplete="off"
              value={props.draft.phone}
              onChange={(phone) => props.onType({ phone })}
              error={props.refused("invalid_phone")}
            />
          </div>
        </div>
      </Card>
      <Card title={t("newOrder.address.title")}>
        <div class="flex flex-col gap-5">
          <AddressFields
            place={props.draft.billing}
            countries={props.countries}
            tried={props.tried}
            companyError={
              props.tried && props.draft.buying && !companyNamed(props.draft)
                ? t("errors.company_name_required")
                : props.refused("company_name_required")
            }
            countryError={props.draft.elsewhere ? undefined : props.refused("ship_to_not_allowed")}
            onChange={(change) => props.onAddress("billing", change)}
          />
          <Checkbox
            label={t("newOrder.buying")}
            checked={props.draft.buying}
            onChange={(buying) => props.onChoose({ buying })}
          />
          <Show when={props.draft.buying}>
            <fieldset class="grid min-w-0 items-start gap-4 @lg:grid-cols-2">
              <legend class="sr-only">{t("newOrder.buying")}</legend>
              <For each={numbers()}>
                {(number) => (
                  <TextField
                    label={t(number.label)}
                    autocomplete="off"
                    value={props.draft[number.key]}
                    onChange={(value) => props.onType({ [number.key]: value })}
                    error={
                      props.tried && number.key === "registration" && !companyNumbered(props.draft)
                        ? t("errors.invalid_registration_number")
                        : props.refused(number.code)
                    }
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
