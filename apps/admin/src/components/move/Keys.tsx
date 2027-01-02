import { Alert, Badge, Button, Card, TextField } from "@platform/ui";
import { createMutation } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import { api, tenantHeader, unwrap } from "../../lib/api.ts";
import { hasKeys, type Move, type PlatformEntry } from "../../lib/moving.ts";
import { CopyField } from "../Secret.tsx";
import { moveError } from "./shared.ts";

export function Keys(props: { move: Move; platform: PlatformEntry; onChange: (m: Move) => void }) {
  const [values, setValues] = createSignal<Record<string, string>>({});
  const [other, setOther] = createSignal(false);
  const stored = () => hasKeys(props.move);
  const save = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.PUT("/admin/v1/moves/{id}/access", {
          params: { header: tenantHeader(), path: { id: props.move.id } },
          body: { values: values() },
        }),
      ),
    onSuccess: (m) => {
      setValues({});
      setOther(false);
      props.onChange(m);
    },
  }));
  return (
    <Card
      labelledBy="move-keys"
      title={t("move.keysTitle")}
      description={t("move.keysText")}
      actions={
        <Show when={stored()}>
          <Badge tone="success">{t("move.keysStored")}</Badge>
        </Show>
      }
    >
      <Show
        when={!stored() || other()}
        fallback={<Button onClick={() => setOther(true)}>{t("move.keysChange")}</Button>}
      >
        <form
          class="flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            save.mutate();
          }}
        >
          <ol class="flex list-decimal flex-col gap-1.5 pl-5 text-sm">
            <For each={props.platform.keySteps}>
              {(step) => <li class="wrap-anywhere">{t(step)}</li>}
            </For>
          </ol>
          <Show when={props.platform.rights}>
            {(rights) => (
              <CopyField
                label={t(rights().label)}
                description={t(rights().hint)}
                value={rights().all.join(",")}
              />
            )}
          </Show>
          <For each={props.platform.keys}>
            {(key) => (
              <TextField
                label={t(key.label)}
                description={key.hint && t(key.hint)}
                type={key.secret ? "password" : "text"}
                autocomplete="off"
                required={!key.optional && !props.move.access.includes(key.name)}
                value={values()[key.name] ?? ""}
                onChange={(value) => setValues({ ...values(), [key.name]: value })}
              />
            )}
          </For>
          <Show when={save.isError}>
            <Alert tone="error">{moveError(save.error)}</Alert>
          </Show>
          <Button
            type="submit"
            class="self-start"
            disabled={!Object.values(values()).some(Boolean)}
            loading={save.isPending}
          >
            {t("move.keysSave")}
          </Button>
        </form>
      </Show>
    </Card>
  );
}
