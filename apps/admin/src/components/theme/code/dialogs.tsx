import { Button, Dialog, TextField } from "@platform/ui";
import { createSignal, type JSX } from "solid-js";
import { t } from "../../../i18n/index.ts";
import { type Changes, componentKey, newComponent } from "../../../lib/theme-code.ts";

function NameDialog(props: {
  title: string;
  label: string;
  hint: (value: string) => string;
  confirm: string;
  start?: string;
  maxLength?: number;
  problem: (value: string) => string | undefined;
  onConfirm: (value: string) => void;
  onClose: () => void;
}) {
  const [value, setValue] = createSignal(props.start ?? "");
  const [tried, setTried] = createSignal(false);
  const problem = () => props.problem(value().trim());
  const id = "code-name-form";
  return (
    <Dialog
      open
      onOpenChange={(open) => !open && props.onClose()}
      title={props.title}
      size="sm"
      footer={
        <>
          <Button onClick={() => props.onClose()}>{t("common.cancel")}</Button>
          <Button variant="confirm" type="submit" form={id}>
            {props.confirm}
          </Button>
        </>
      }
    >
      <form
        id={id}
        onSubmit={(e) => {
          e.preventDefault();
          setTried(true);
          if (!problem()) props.onConfirm(value().trim());
        }}
      >
        <TextField
          label={props.label}
          value={value()}
          onChange={setValue}
          description={props.hint(value().trim())}
          maxLength={props.maxLength}
          error={tried() ? problem() : undefined}
        />
      </form>
    </Dialog>
  );
}

interface Common {
  taken: (path: string) => boolean;
  onClose: () => void;
}

export function NewComponentDialog(
  props: Common & { onCreate: (files: Changes, first: string) => void },
) {
  const pathOf = (name: string) => `src/sections/custom/${componentKey(name) ?? "…"}`;
  return (
    <NameDialog
      title={t("themes.code.newComponent")}
      label={t("themes.code.componentName")}
      hint={(name) => t("themes.code.componentHint", { path: pathOf(name) })}
      maxLength={60}
      confirm={t("themes.code.create")}
      problem={(name) => {
        if (!componentKey(name)) return t("themes.code.componentInvalid");
        const path = pathOf(name);
        return props.taken(`${path}.astro`) || props.taken(`${path}.json`)
          ? t("themes.code.taken")
          : undefined;
      }}
      onConfirm={(name) =>
        props.onCreate(newComponent(name, componentKey(name) ?? ""), `${pathOf(name)}.astro`)
      }
      onClose={props.onClose}
    />
  );
}

export function PathDialog(
  props: Common & { title: string; confirm: string; start: string; onPath: (path: string) => void },
) {
  return (
    <NameDialog
      title={props.title}
      label={t("themes.code.path")}
      hint={() => t("themes.code.pathHint")}
      confirm={props.confirm}
      start={props.start}
      problem={(path) => (!path || props.taken(path) ? t("themes.code.taken") : undefined)}
      onConfirm={props.onPath}
      onClose={props.onClose}
    />
  );
}

export function SaveDialog(props: {
  summary: JSX.Element;
  pending: boolean;
  onSave: (note: string) => void;
  onClose: () => void;
}) {
  const [note, setNote] = createSignal("");
  const id = "code-save-form";
  return (
    <Dialog
      open
      onOpenChange={(open) => !open && !props.pending && props.onClose()}
      title={t("themes.code.saveTitle")}
      description={t("themes.code.saveDesc")}
      size="sm"
      footer={
        <>
          <Button disabled={props.pending} onClick={() => props.onClose()}>
            {t("common.cancel")}
          </Button>
          <Button variant="confirm" type="submit" form={id} loading={props.pending}>
            {t("themes.code.save")}
          </Button>
        </>
      }
    >
      <form
        id={id}
        class="flex flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          props.onSave(note().trim());
        }}
      >
        {props.summary}
        <TextField
          label={t("themes.code.note")}
          description={t("themes.code.noteHint")}
          value={note()}
          onChange={setNote}
          maxLength={200}
        />
      </form>
    </Dialog>
  );
}

export function MeanwhileDialog(props: {
  base: number;
  live: number;
  pending: boolean;
  onMove: () => void;
  onKeep: () => void;
  onClose: () => void;
}) {
  return (
    <Dialog
      open
      onOpenChange={(open) => !open && !props.pending && props.onClose()}
      title={t("themes.code.meanwhileTitle")}
      description={t("themes.code.meanwhile", { base: props.base, live: props.live })}
      closeLabel={t("common.close")}
      size="sm"
      footer={
        <>
          <Button disabled={props.pending} onClick={() => props.onKeep()}>
            {t("themes.code.keepBase")}
          </Button>
          <Button variant="confirm" loading={props.pending} onClick={() => props.onMove()}>
            {t("themes.code.moveTo", { live: props.live })}
          </Button>
        </>
      }
    >
      {null}
    </Dialog>
  );
}
