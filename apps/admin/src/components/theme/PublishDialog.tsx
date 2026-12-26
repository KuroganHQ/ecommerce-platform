import { ConfirmDialog, showToast } from "@platform/ui";
import { createMutation, useQueryClient } from "@tanstack/solid-query";
import { t } from "../../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import { changedKeys } from "../../lib/look.ts";
import { tenantKey } from "../../lib/me.ts";
import { useThemeVersion } from "../../lib/queries.ts";
import { outdatedPreset, tokenGroups } from "../../lib/themes.ts";
import { lostSections } from "../home/names.ts";
import { leftOut } from "./PresetGallery.tsx";

type Version = Schemas["RevisionSummary"];

/** Puts a version in the shop after one confirmation that says what else it brings. */
export function PublishDialog(props: {
  version: Version | undefined;
  live: Version | undefined;
  /** The AI edit to accept first; the server still checks both steps. */
  accept?: string;
  words?: { title: string; confirm: string };
  refused?: string;
  onRefused?: (id: string) => void;
  onAgain?: (preset: string) => void;
  onClose: () => void;
  onPublished?: (version: Version) => void;
  onFailed: (error: unknown) => void;
}) {
  const qc = useQueryClient();
  const now = useThemeVersion(() => (props.version ? props.live?.id : undefined));
  const next = useThemeVersion(() => props.version?.id);
  const bringsOtherLook = () => {
    const [a, b] = [now.data?.tokens, next.data?.tokens];
    return !!a && !!b && changedKeys(tokenGroups(a), tokenGroups(b)).length > 0;
  };
  const outdated = () => outdatedPreset(props.version, props.live, props.refused);
  const back = () => props.version?.status === "superseded";
  const refresh = () =>
    Promise.all(
      ["theme-revisions", "theme-ai-runs", "theme-ai-run", "look"].map((key) =>
        qc.invalidateQueries({ queryKey: tenantKey(key) }),
      ),
    );
  const publish = createMutation(() => ({
    mutationFn: async ({ id, run }: { id: string; run: string | undefined }) => {
      const at = (path: string) => ({ params: { header: tenantHeader(), path: { id: path } } });
      if (run) await unwrap(api.POST("/admin/v1/themes/ai-runs/{id}/accept", at(run)));
      return unwrap(api.POST("/admin/v1/themes/revisions/{id}/publish", at(id)));
    },
    onSuccess: async (r: Version) => {
      props.onClose();
      await refresh();
      props.onPublished?.(r);
      showToast({
        title: t("themes.published", { number: r.number }),
        closeLabel: t("common.close"),
      });
    },
    onError: async (e: unknown, { id }) => {
      if (e instanceof ApiError && e.code === "preset_outdated" && props.onRefused)
        props.onRefused(id);
      else {
        props.onClose();
        props.onFailed(e);
      }
      await refresh();
    },
  }));
  const title = () => {
    const number = props.version?.number ?? 0;
    if (outdated()) return t("themes.presets.outdatedTitle", { number });
    if (back()) return t("themes.rollbackTitle", { number });
    return props.words?.title ?? t("themes.publishTitle", { number });
  };
  const confirm = () => {
    if (outdated()) return t("themes.presets.again");
    return back() ? t("themes.rollback") : (props.words?.confirm ?? t("themes.publish"));
  };
  return (
    <ConfirmDialog
      open={Boolean(props.version)}
      onOpenChange={(open) => !open && props.onClose()}
      title={title()}
      description={
        outdated()
          ? t("themes.presets.outdated")
          : [
              t("themes.publishDesc"),
              lostSections(next),
              leftOut(next),
              props.version?.change !== "preset" && bringsOtherLook() && t("look.versionBrings"),
            ]
              .filter(Boolean)
              .join(" ")
      }
      confirmLabel={confirm()}
      cancelLabel={t("common.cancel")}
      pending={publish.isPending || now.isFetching || next.isFetching}
      onConfirm={() => {
        const preset = outdated();
        const id = props.version?.id;
        if (preset) {
          props.onClose();
          props.onAgain?.(preset);
        } else if (id) publish.mutate({ id, run: props.accept });
      }}
    />
  );
}
