import { Alert, Badge, Button, Card, TextField } from "@platform/ui";
import { createMutation } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import { api, tenantHeader, unwrap } from "../../lib/api.ts";
import type { Move, PlatformEntry } from "../../lib/moving.ts";
import { moveError } from "./shared.ts";

/** The keys of a connection. What is stored never comes back, only that it is there. */
export function Keys(props: { move: Move; platform: PlatformEntry; onChange: (m: Move) => void }) {
  const [values, setValues] = createSignal<Record<string, string>>({});
  const stored = () => props.platform.keys.every((k) => props.move.access.includes(k.name));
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
      <form
        class="flex flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          save.mutate();
        }}
      >
        <ol class="flex list-decimal flex-col gap-1.5 pl-5 text-sm">
          <For each={props.platform.keySteps}>{(step) => <li>{t(step)}</li>}</For>
        </ol>
        <For each={props.platform.keys}>
          {(key) => (
            <TextField
              label={t(key.label)}
              type={key.secret ? "password" : "text"}
              autocomplete="off"
              required={!props.move.access.includes(key.name)}
              value={values()[key.name] ?? ""}
              onChange={(value) => setValues({ ...values(), [key.name]: value })}
            />
          )}
        </For>
        <Show when={save.isError}>
          <Alert tone="error">{moveError(save.error)}</Alert>
        </Show>
        <Show when={Object.values(values()).some(Boolean)}>
          <Button type="submit" class="self-start" loading={save.isPending}>
            {t("move.keysSave")}
          </Button>
        </Show>
      </form>
    </Card>
  );
}
