import {
  Badge,
  Button,
  Card,
  Collapse,
  Dialog,
  PermissionDenied,
  showToast,
  TextField,
} from "@platform/ui";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { ApiProblem } from "../components/CheckoutSettings.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { formatDateTime, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";

export default function Carriers() {
  const { can } = useMembership();
  const query = createQuery(() => ({
    queryKey: tenantKey("carriers"),
    enabled: can("admin"),
    queryFn: () => unwrap(api.GET("/admin/v1/carriers", { params: { header: tenantHeader() } })),
  }));
  return (
    <>
      <PageHeader title={t("fulfillment.carriers")} description={t("fulfillment.carriersDesc")} />
      <Show
        when={can("admin")}
        fallback={
          <PermissionDenied
            title={t("common.forbiddenTitle")}
            description={t("common.forbiddenDesc")}
          />
        }
      >
        <QueryState query={query}>
          {(data) => (
            <div class="grid items-start gap-4 @3xl:grid-cols-2">
              <For each={["packeta", "ppl"] as const}>
                {(carrier) => (
                  <CarrierForm
                    carrier={carrier}
                    account={data.items.find((a) => a.carrier === carrier)}
                  />
                )}
              </For>
            </div>
          )}
        </QueryState>
      </Show>
    </>
  );
}

function CarrierForm(props: {
  carrier: Schemas["CarrierKind"];
  account?: Schemas["CarrierAccount"];
}) {
  const qc = useQueryClient();
  const key = tenantKey("carriers");
  const [sender, setSender] = createSignal(props.account?.sender_label ?? "");
  const [password, setPassword] = createSignal("");
  const [clientId, setClientId] = createSignal("");
  const [secret, setSecret] = createSignal("");
  const [removing, setRemoving] = createSignal(false);
  const packeta = () => props.carrier === "packeta";
  const passwordValid = () => !password() || /^[a-fA-F0-9]{32}$/.test(password());
  const clearSecrets = () => {
    setPassword("");
    setClientId("");
    setSecret("");
  };
  const saved = () => {
    clearSecrets();
    setRemoving(false);
    showToast({ title: t("common.saved"), closeLabel: t("common.close") });
    void qc.invalidateQueries({ queryKey: key });
  };
  // The shared authed fetch parks 401 reauth_required and retries once after ReauthDialog.
  const save = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.PUT("/admin/v1/carriers/{carrier}", {
          params: { header: tenantHeader(), path: { carrier: props.carrier } },
          body: {
            sender_label: sender().trim(),
            ...(packeta()
              ? { api_password: password() || undefined }
              : { client_id: clientId() || undefined, client_secret: secret() || undefined }),
          },
        }),
      ),
    onSuccess: saved,
  }));
  const remove = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.DELETE("/admin/v1/carriers/{carrier}", {
          params: { header: tenantHeader(), path: { carrier: props.carrier } },
        }),
      ),
    onSuccess: saved,
  }));
  const pending = () => save.isPending || remove.isPending;
  const name = () => t(`fulfillment.name_${props.carrier}`);
  const form = () => (
    <form
      class="flex flex-col gap-4"
      onSubmit={(event) => {
        event.preventDefault();
        if (passwordValid() && !pending()) save.mutate();
      }}
    >
      <fieldset disabled={pending()} class="flex min-w-0 flex-col gap-4">
        <TextField
          label={t("fulfillment.senderLabel")}
          description={t("fulfillment.senderHint")}
          required
          value={sender()}
          onChange={setSender}
        />
        <Show
          when={packeta()}
          fallback={
            <>
              <TextField
                label={t("fulfillment.clientId")}
                description={t("fulfillment.pplHint")}
                autocomplete="off"
                value={clientId()}
                onChange={setClientId}
                required={!props.account?.configured || Boolean(secret())}
              />
              <TextField
                label={t("fulfillment.clientSecret")}
                type="password"
                autocomplete="new-password"
                value={secret()}
                onChange={setSecret}
                required={!props.account?.configured || Boolean(clientId())}
              />
            </>
          }
        >
          <TextField
            label={t("fulfillment.apiPassword")}
            type="password"
            autocomplete="new-password"
            value={password()}
            onChange={setPassword}
            required={!props.account?.configured}
            maxLength={32}
            description={t("fulfillment.packetaHint")}
            error={!passwordValid() && t("fulfillment.packetaHint")}
          />
        </Show>
        <Show when={props.account?.configured}>
          <p class="text-sm text-muted-foreground">{t("fulfillment.secretHint")}</p>
        </Show>
        <Show when={props.account?.public_key}>
          {(key) => (
            <p class="text-sm break-all text-muted-foreground">
              {t("fulfillment.publicKey")}: <span class="font-mono text-xs">{key()}</span>
            </p>
          )}
        </Show>
      </fieldset>
      <ApiProblem error={save.error} />
      <div class="flex flex-wrap gap-2 pt-1">
        <Button
          type="submit"
          variant="confirm"
          loading={save.isPending}
          disabled={pending() || !passwordValid()}
        >
          {t("common.save")}
        </Button>
        <Show when={props.account?.configured}>
          <Button
            variant="danger"
            category="secondary"
            disabled={pending()}
            onClick={() => {
              remove.reset();
              setRemoving(true);
            }}
          >
            {t("fulfillment.disconnect")}
          </Button>
        </Show>
      </div>
    </form>
  );
  return (
    <Card
      title={name()}
      actions={
        <Show
          when={props.account?.configured}
          fallback={<Badge>{t("fulfillment.notConfigured")}</Badge>}
        >
          <Show
            when={props.account?.last_label_at}
            fallback={
              <>
                <Badge tone="info">{t("fulfillment.configured")}</Badge>
                <Badge tone="warning">{t("fulfillment.notChecked")}</Badge>
              </>
            }
          >
            <Badge tone="success">{t("fulfillment.accepted")}</Badge>
          </Show>
        </Show>
      }
    >
      <p class="text-sm">{t(`fulfillment.about_${props.carrier}`)}</p>
      <Show when={props.account?.configured && props.account.updated_at}>
        {(at) => (
          <p class="figures mt-1 text-sm text-muted-foreground">
            {props.account?.last_label_at
              ? t("fulfillment.acceptedOn", { date: formatDateTime(props.account.last_label_at) })
              : t("fulfillment.savedOn", { date: formatDateTime(at()) })}
          </p>
        )}
      </Show>
      <Show when={props.account?.configured} fallback={<div class="mt-4">{form()}</div>}>
        <Collapse
          class="mt-3"
          summary={
            <span>
              {t("fulfillment.changeCarrier")}
              <span class="sr-only">: {name()}</span>
            </span>
          }
        >
          {form()}
        </Collapse>
      </Show>
      <Dialog
        open={removing()}
        onOpenChange={(open) => !pending() && setRemoving(open)}
        title={t("fulfillment.removeCarrier", { carrier: name() })}
        description={t("fulfillment.removeCarrierHint")}
      >
        <ApiProblem error={remove.error} />
        <div class="flex justify-end gap-2">
          <Button disabled={pending()} onClick={() => setRemoving(false)}>
            {t("common.cancel")}
          </Button>
          <Button variant="danger" loading={remove.isPending} onClick={() => remove.mutate()}>
            {t("fulfillment.disconnect")}
          </Button>
        </div>
      </Dialog>
    </Card>
  );
}
