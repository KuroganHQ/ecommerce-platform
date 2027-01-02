import { Alert, Badge, Button, Card, Collapse, TextField } from "@platform/ui";
import { createMutation } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import { api, tenantHeader, unwrap } from "../../lib/api.ts";
import { hasKeys, type KeyEntry, type Move, type PlatformEntry } from "../../lib/moving.ts";
import { moveError } from "./shared.ts";

export function Keys(props: { move: Move; platform: PlatformEntry; onChange: (m: Move) => void }) {
  const [values, setValues] = createSignal<Record<string, string>>({});
  const stored = () => hasKeys(props.platform, props.move);
  const optional = () => props.platform.keys.filter((k) => k.optional);
  const startedOptional = () => optional().some((k) => values()[k.name]);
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
  const field = (key: KeyEntry) => (
    <TextField
      label={t(key.label)}
      description={key.hint && t(key.hint)}
      type={key.secret ? "password" : "text"}
      autocomplete="off"
      placeholder={props.move.access.includes(key.name) ? "••••••••" : undefined}
      required={!props.move.access.includes(key.name) && (!key.optional || startedOptional())}
      value={values()[key.name] ?? ""}
      onChange={(value) => setValues({ ...values(), [key.name]: value })}
    />
  );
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
        <For each={props.platform.keys.filter((k) => !k.optional)}>{field}</For>
        <Show when={props.platform.optionalStep}>
          {(step) => (
            <Collapse
              summary={t("move.keysOptional")}
              open={optional().some((k) => props.move.access.includes(k.name))}
            >
              <div class="flex flex-col gap-4">
                <p class="text-sm">{t(step())}</p>
                <For each={optional()}>{field}</For>
              </div>
            </Collapse>
          )}
        </Show>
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
