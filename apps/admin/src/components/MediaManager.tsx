import {
  Badge,
  Button,
  buttonClass,
  Collapse,
  Icon,
  Menu,
  ProgressBar,
  SelectField,
  showToast,
  TextField,
  type Tone,
} from "@platform/ui";
import { createQuery } from "@tanstack/solid-query";
import { createEffect, createSignal, For, Index, onCleanup, Show } from "solid-js";
import { contentLocales, errorMessage, t } from "../i18n/index.ts";
import { altField, useAiMarks } from "../lib/ai.ts";
import { api, tenantHeader, unwrap } from "../lib/api.ts";
import { mediaUrl } from "../lib/config.ts";
import { tenantKey } from "../lib/me.ts";
import { altTextLocales, type MediaDraft, move } from "../lib/product-form.ts";
import { useMarkets } from "../lib/queries.ts";
import { ACCEPTED_TYPES, type Asset, checkFile, uploadImage } from "../lib/upload.ts";

const statusTone: Record<Asset["status"], Tone> = {
  pending: "neutral",
  processing: "info",
  ready: "success",
  failed: "error",
};

export interface VariantName {
  key: string;
  label: string;
}

function thumbnail(asset: Asset): string | undefined {
  const sorted = [...asset.variants].sort((a, b) => a.width - b.width);
  const pick = sorted.find((v) => v.format === "webp") ?? sorted[0];
  return pick ? mediaUrl(pick.key) : undefined;
}

/** One asset's status, polled while the worker renders its variants. */
function useAsset(id: () => string) {
  return createQuery(() => ({
    queryKey: tenantKey("asset", id()),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/assets/{id}", {
          params: { header: tenantHeader(), path: { id: id() } },
        }),
      ),
    refetchInterval: (q) => {
      const s = q.state.data?.status;
      return s === "pending" || s === "processing" ? 1500 : false;
    },
  }));
}

function MediaTile(props: {
  media: MediaDraft;
  index: number;
  count: number;
  variants: VariantName[];
  aiLocales: string[];
  marketLocales: string[];
  onChange: (m: MediaDraft) => void;
  onMove: (delta: number) => void;
  onRemove: () => void;
}) {
  const asset = useAsset(() => props.media.asset_id);
  const [open, setOpen] = createSignal(false);
  const label = () => t("editor.image", { n: props.index + 1 });
  const locales = () => altTextLocales(props.marketLocales, props.media.alt_i18n ?? {});
  const described = () => locales().filter((l) => props.media.alt_i18n?.[l]?.trim());
  const statusLabel = (s: Asset["status"]) =>
    ({
      pending: t("editor.assetPending"),
      processing: t("editor.assetProcessing"),
      ready: t("editor.assetReady"),
      failed: t("editor.assetFailed"),
    })[s];
  return (
    <li
      class="flex min-w-0 flex-col gap-1"
      classList={{ "col-span-full rounded-md border border-border p-3": open() }}
      aria-label={label()}
    >
      <div
        class="relative grid aspect-square w-full place-items-center overflow-hidden rounded-md border border-border bg-subtle"
        classList={{ "max-w-40": open() }}
      >
        <Show
          when={asset.data?.status === "ready" && asset.data}
          fallback={
            <Show
              when={asset.data}
              fallback={<span class="text-xs text-muted-foreground">{label()}</span>}
            >
              {(a) => <Badge tone={statusTone[a().status]}>{statusLabel(a().status)}</Badge>}
            </Show>
          }
        >
          {(a) => (
            <img
              src={thumbnail(a())}
              alt={props.media.alt_i18n?.[contentLocales()[0] ?? "cs"] || label()}
              class="size-full object-cover"
              loading="lazy"
            />
          )}
        </Show>
        <Show when={props.index === 0}>
          <span class="absolute bottom-1.5 left-1.5">
            <Badge tone="neutral">{t("editor.mainImage")}</Badge>
          </span>
        </Show>
        <div class="absolute top-1.5 right-1.5">
          <Menu
            triggerLabel={`${t("common.actions")}: ${label()}`}
            trigger={<Icon name="ellipsis_v" />}
            triggerClass={buttonClass({ size: "small", iconOnly: true })}
            items={[
              {
                label: t("editor.makeMain"),
                disabled: props.index === 0,
                onSelect: () => props.onMove(-props.index),
              },
              {
                label: t("editor.moveEarlier"),
                disabled: props.index === 0,
                onSelect: () => props.onMove(-1),
              },
              {
                label: t("editor.moveLater"),
                disabled: props.index === props.count - 1,
                onSelect: () => props.onMove(1),
              },
              {
                label: t("common.remove"),
                danger: true,
                separatorBefore: true,
                onSelect: () => props.onRemove(),
              },
            ]}
          />
        </div>
      </div>
      <Show when={asset.data?.error}>
        <span class="text-xs text-error-700">{asset.data?.error}</span>
      </Show>
      <Collapse
        open={open()}
        onToggle={setOpen}
        summary={
          <span class="min-w-0 font-normal">
            {t("editor.altTexts")}
            <span class="text-muted-foreground">
              {" "}
              ({described().length > 0 ? described().join(", ") : t("editor.altTextsNone")})
            </span>
          </span>
        }
      >
        <div class="-ml-5 flex flex-col gap-4">
          <div class="grid gap-4 @xl:grid-cols-3">
            <For each={locales()}>
              {(l) => (
                <TextField
                  label={`${t("editor.altText")} (${l})`}
                  description={
                    props.aiLocales.includes(l) && props.media.alt_i18n?.[l]
                      ? t("ai.aiLabel")
                      : undefined
                  }
                  value={props.media.alt_i18n?.[l] ?? ""}
                  maxLength={500}
                  onChange={(v) =>
                    props.onChange({
                      ...props.media,
                      alt_i18n: { ...props.media.alt_i18n, [l]: v },
                    })
                  }
                />
              )}
            </For>
          </div>
          <Show when={props.variants.length > 1}>
            <SelectField
              class="max-w-xs"
              label={t("editor.appliesTo")}
              value={props.media.variant ?? ""}
              options={[
                { value: "", label: t("editor.wholeProduct") },
                ...props.variants.map((v) => ({ value: v.key, label: v.label })),
              ]}
              onChange={(v) => props.onChange({ ...props.media, variant: v || null })}
            />
          </Show>
        </div>
      </Collapse>
    </li>
  );
}

interface Uploading {
  id: string;
  name: string;
  progress: number;
}

/** Product images: presigned upload with progress, processing status, alt texts, ordering. */
export function MediaManager(props: {
  media: MediaDraft[];
  variants: VariantName[];
  aiMarksFor?: string;
  onChange: (media: MediaDraft[]) => void;
  onUploading?: (running: boolean) => void;
}) {
  const [uploads, setUploads] = createSignal<Uploading[]>([]);
  createEffect(() => props.onUploading?.(uploads().length > 0));
  const marks = useAiMarks(
    () => "product",
    () => props.aiMarksFor,
  );
  const markets = useMarkets();
  const marketLocales = () => (markets.data?.items ?? []).flatMap((m) => m.locales);
  const aiLocales = (assetId: string) =>
    (marks.data?.items ?? []).filter((m) => m.field === altField(assetId)).map((m) => m.locale);
  let input!: HTMLInputElement;

  const update = (id: string, progress: number) =>
    setUploads((list) => list.map((u) => (u.id === id ? { ...u, progress } : u)));

  let alive = true;
  onCleanup(() => {
    alive = false;
  });

  const onFiles = async (files: FileList | null) => {
    for (const file of Array.from(files ?? [])) {
      const check = checkFile(file);
      if (check !== "ok") {
        showToast({
          title: t("editor.uploadFailed", { name: file.name }),
          description: t(`errors.${check}`),
          tone: "error",
          closeLabel: t("common.close"),
        });
        continue;
      }
      const id = crypto.randomUUID();
      setUploads((list) => [...list, { id, name: file.name, progress: 0 }]);
      try {
        const asset = await uploadImage(file, (p) => update(id, p));
        if (alive) props.onChange([...props.media, { asset_id: asset.id, alt_i18n: {} }]);
      } catch (err) {
        if (alive)
          showToast({
            title: t("editor.uploadFailed", { name: file.name }),
            description: errorMessage(err),
            tone: "error",
            closeLabel: t("common.close"),
          });
      } finally {
        setUploads((list) => list.filter((u) => u.id !== id));
      }
    }
    input.value = "";
  };

  return (
    <div class="@container flex flex-col gap-4">
      <Show when={props.media.length > 0}>
        <ol class="grid grid-cols-2 gap-3 @md:grid-cols-3 @xl:grid-cols-4">
          <Index each={props.media}>
            {(m, i) => (
              <MediaTile
                media={m()}
                index={i}
                count={props.media.length}
                variants={props.variants}
                aiLocales={aiLocales(m().asset_id)}
                marketLocales={marketLocales()}
                onChange={(next) => props.onChange(props.media.map((x, j) => (j === i ? next : x)))}
                onMove={(d) => props.onChange(move(props.media, i, d))}
                onRemove={() => props.onChange(props.media.filter((_, j) => j !== i))}
              />
            )}
          </Index>
        </ol>
      </Show>
      <div class="flex flex-wrap items-center gap-3">
        <input
          ref={input}
          id="media-upload"
          type="file"
          multiple
          tabIndex={-1}
          aria-label={t("editor.upload")}
          accept={ACCEPTED_TYPES.join(",")}
          class="sr-only"
          onChange={(e) => void onFiles(e.currentTarget.files)}
        />
        <Button icon="upload" onClick={() => input.click()}>
          {t("editor.upload")}
        </Button>
        <span class="text-sm text-muted-foreground">{t("editor.uploadHint")}</span>
      </div>
      <For each={uploads()}>
        {(u) => (
          <div class="max-w-md">
            <ProgressBar
              label={t("editor.uploading", { name: u.name })}
              showLabel
              max={100}
              value={Math.round(u.progress * 100)}
            />
          </div>
        )}
      </For>
    </div>
  );
}
