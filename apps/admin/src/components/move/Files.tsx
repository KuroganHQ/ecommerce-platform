import {
  Alert,
  Badge,
  Button,
  Card,
  Checkbox,
  Collapse,
  FileInput,
  Icon,
  ProgressBar,
  SelectField,
  TextField,
} from "@platform/ui";
import { createMutation } from "@tanstack/solid-query";
import { createSignal, createUniqueId, For, Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import { api, tenantHeader, unwrap } from "../../lib/api.ts";
import {
  type FileEntry,
  fieldKey,
  type Move,
  type MoveFile,
  type PlatformEntry,
} from "../../lib/moving.ts";
import { putFile } from "../../lib/upload.ts";
import { moveError } from "./shared.ts";

const MB = 1024 * 1024;
export const savingAnswer = ["move-answer"];

export function Files(props: { move: Move; platform: PlatformEntry; onChange: (m: Move) => void }) {
  return (
    <section aria-labelledby="move-files" class="flex flex-col gap-4">
      <div>
        <h2 id="move-files" class="text-lg font-bold text-heading">
          {t("move.filesTitle")}
        </h2>
        <p class="max-w-prose text-sm text-pretty">{t("move.filesLead")}</p>
      </div>
      <For each={props.platform.files}>
        {(entry) => <FileCard entry={entry} move={props.move} onChange={props.onChange} />}
      </For>
      <For each={props.platform.answers}>
        {(answer) => <Answer answer={answer} move={props.move} onChange={props.onChange} />}
      </For>
    </section>
  );
}

function Answer(props: {
  answer: NonNullable<PlatformEntry["answers"]>[number];
  move: Move;
  onChange: (m: Move) => void;
}) {
  const save = createMutation(() => ({
    mutationKey: savingAnswer,
    mutationFn: (yes: boolean) =>
      unwrap(
        api.PUT("/admin/v1/moves/{id}/access", {
          params: { header: tenantHeader(), path: { id: props.move.id } },
          body: { values: { [props.answer.name]: yes ? "yes" : "" } },
        }),
      ),
    onSuccess: props.onChange,
  }));
  return (
    <div class="flex flex-col gap-2">
      <Checkbox
        label={t(props.answer.label)}
        description={t(props.answer.hint)}
        checked={save.isPending ? save.variables : props.move.access.includes(props.answer.name)}
        disabled={save.isPending}
        onChange={(yes) => save.mutate(yes)}
      />
      <Show when={save.isError}>
        <Alert tone="error">{moveError(save.error)}</Alert>
      </Show>
    </div>
  );
}

function FileCard(props: { entry: FileEntry; move: Move; onChange: (m: Move) => void }) {
  const id = `move-file-${props.entry.kind}`;
  const inputId = createUniqueId();
  const [progress, setProgress] = createSignal<number>();
  const [other, setOther] = createSignal(false);
  const [link, setLink] = createSignal("");
  const [linking, setLinking] = createSignal(false);
  const file = (): MoveFile | undefined => props.move.files[props.entry.kind];
  const linked = () => props.move.access.includes(props.entry.kind);
  const given = () => Boolean(file()?.checked || linked());
  const path = () => ({ id: props.move.id, kind: props.entry.kind });
  const title = () => t(props.entry.title);
  const accept = (m: Move) => {
    setOther(false);
    setLink("");
    setLinking(false);
    props.onChange(m);
  };
  const upload = createMutation(() => ({
    mutationFn: async (chosen: File) => {
      if (chosen.size > 100 * MB)
        throw new Error(t("move.error.file_too_large", { file: title() }));
      const header = tenantHeader();
      setProgress(0);
      const { upload: target } = await unwrap(
        api.POST("/admin/v1/moves/{id}/files/{kind}", {
          params: { header, path: path() },
          body: { name: chosen.name, size: chosen.size },
        }),
      );
      await putFile(target.url, target.headers, chosen, setProgress);
      return unwrap(
        api.POST("/admin/v1/moves/{id}/files/{kind}/check", {
          params: { header, path: path() },
          body: {},
        }),
      );
    },
    onSettled: () => setProgress(undefined),
    onSuccess: accept,
  }));
  const save = createMutation(() => ({
    mutationFn: (value: string) =>
      unwrap(
        api.PUT("/admin/v1/moves/{id}/access", {
          params: { header: tenantHeader(), path: { id: props.move.id } },
          body: { values: { [props.entry.kind]: value } },
        }),
      ),
    onSuccess: accept,
  }));
  const remove = createMutation(() => ({
    mutationFn: async () => {
      if (linked()) return save.mutateAsync("");
      return unwrap(
        api.DELETE("/admin/v1/moves/{id}/files/{kind}", {
          params: { header: tenantHeader(), path: path() },
        }),
      );
    },
    onSuccess: accept,
  }));
  const error = () => upload.error ?? save.error ?? remove.error;
  const busy = () => upload.isPending || save.isPending || remove.isPending;
  return (
    <Card
      labelledBy={id}
      title={title()}
      description={t(props.entry.text)}
      actions={
        <Show when={given()}>
          <Badge tone={file()?.missing.length ? "turn" : "success"}>
            {file()?.missing.length ? t("move.matchTitle") : t("move.recognized")}
          </Badge>
        </Show>
      }
    >
      <div class="flex flex-col gap-3">
        <Show when={given()}>
          <div class="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm">
            <Icon name="document" class="shrink-0 text-muted-foreground" />
            <span class="min-w-0 flex-1 basis-40 wrap-anywhere">
              {file()?.name ?? t("move.linkSaved")}
            </span>
            <Button category="tertiary" size="small" onClick={() => setOther(!other())}>
              {t("move.replace")}
            </Button>
            <Button
              category="tertiary"
              size="small"
              iconOnly
              icon="close"
              aria-label={t("move.remove", { file: title() })}
              loading={remove.isPending}
              onClick={() => remove.mutate()}
            />
          </div>
        </Show>
        <Show when={file()?.checked && file()}>
          {(f) => (
            <Columns entry={props.entry} file={f()} move={props.move} onChange={props.onChange} />
          )}
        </Show>
        <Show when={!given() || other()}>
          <div class="flex flex-wrap items-center gap-x-4 gap-y-2">
            <FileInput
              id={inputId}
              aria-label={t("move.uploadOf", { file: title() })}
              accept={props.entry.accept}
              chooseLabel={t("move.upload")}
              emptyLabel=""
              icon="upload"
              reset
              disabled={busy()}
              onChange={(chosen) => chosen && upload.mutate(chosen)}
            />
            <Show when={props.entry.link}>
              <Button
                category="tertiary"
                icon="link"
                aria-expanded={linking()}
                onClick={() => setLinking(!linking())}
              >
                {t("move.orLink")}
              </Button>
            </Show>
          </div>
          <Show when={progress() !== undefined}>
            <ProgressBar
              showLabel
              tone="info"
              label={t("move.uploading")}
              max={1}
              value={progress() ?? 0}
            />
          </Show>
          <Show when={linking()}>
            <form
              class="flex flex-col gap-2"
              onSubmit={(e) => {
                e.preventDefault();
                save.mutate(link());
              }}
            >
              <TextField
                label={t("move.link")}
                description={t("move.linkHint")}
                placeholder="https://"
                inputMode="url"
                autocomplete="off"
                required
                value={link()}
                onChange={setLink}
              />
              <Button type="submit" class="self-start" loading={save.isPending}>
                {t("move.linkSave")}
              </Button>
            </form>
          </Show>
          <Collapse summary={t("move.how")} open={props.entry.first}>
            <ol class="flex list-decimal flex-col gap-1.5 pl-5 text-sm">
              <For each={props.entry.steps}>{(step) => <li>{t(step)}</li>}</For>
            </ol>
          </Collapse>
        </Show>
        <Show when={error()}>
          <Alert tone="error">{moveError(error(), title())}</Alert>
        </Show>
      </div>
    </Card>
  );
}

function Columns(props: {
  entry: FileEntry;
  file: MoveFile;
  move: Move;
  onChange: (m: Move) => void;
}) {
  const [chosen, setChosen] = createSignal<Record<string, string>>({});
  const unknown = () => props.entry.ask.filter((f) => !props.file.columns[f]);
  const save = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.POST("/admin/v1/moves/{id}/files/{kind}/check", {
          params: {
            header: tenantHeader(),
            path: { id: props.move.id, kind: props.entry.kind },
          },
          body: { columns: { ...props.file.columns, ...chosen() } },
        }),
      ),
    onSuccess: (m) => {
      setChosen({});
      props.onChange(m);
    },
  }));
  const field = (name: string, required: boolean) => (
    <SelectField
      label={t(fieldKey(props.entry.kind, name))}
      description={required ? t("move.required") : undefined}
      value={chosen()[name] ?? ""}
      onChange={(header) => setChosen({ ...chosen(), [name]: header })}
      options={[
        { value: "", label: t("move.matchNone") },
        ...props.file.headers.filter(Boolean).map((h) => ({ value: h, label: h })),
      ]}
    />
  );
  return (
    <Show when={props.file.format === "csv" && (props.file.missing.length || unknown().length)}>
      <form
        class="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          save.mutate();
        }}
      >
        <Show when={props.file.missing.length}>
          <fieldset class="flex min-w-0 flex-col gap-3">
            <legend class="text-sm font-semibold text-heading">{t("move.matchTitle")}</legend>
            <p class="text-sm">{t("move.matchText")}</p>
            <div class="grid gap-3 @2xl:grid-cols-3">
              <For each={props.file.missing}>{(name) => field(name, true)}</For>
            </div>
          </fieldset>
        </Show>
        <Show when={unknown().length}>
          <Collapse summary={t("move.matchMore")}>
            <div class="grid gap-3 @2xl:grid-cols-3">
              <For each={unknown()}>{(name) => field(name, false)}</For>
            </div>
          </Collapse>
        </Show>
        <Show when={Object.values(chosen()).some(Boolean)}>
          <Button type="submit" class="self-start" loading={save.isPending}>
            {t("move.matchSave")}
          </Button>
        </Show>
        <Show when={save.isError}>
          <Alert tone="error">{moveError(save.error, t(props.entry.title))}</Alert>
        </Show>
      </form>
    </Show>
  );
}
