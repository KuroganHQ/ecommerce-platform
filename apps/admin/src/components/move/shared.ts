import { createQuery } from "@tanstack/solid-query";
import { errorMessage, t } from "../../i18n/index.ts";
import { move as texts } from "../../i18n/move/en.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import { tenantKey } from "../../lib/me.ts";
import { isBusy, type Move, picturesLeft, platformOf, shownMove } from "../../lib/moving.ts";

export function useMoves(enabled: () => boolean = () => true) {
  return createQuery(() => ({
    queryKey: tenantKey("moves"),
    queryFn: () => unwrap(api.GET("/admin/v1/moves", { params: { header: tenantHeader() } })),
    enabled: enabled(),
    refetchOnMount: "always",
    refetchInterval: (q) => {
      const shown = shownMove(q.state.data?.items ?? []);
      if (shown && isBusy(shown)) return 2000;
      return shown && picturesLeft(shown) > 0 ? 5000 : false;
    },
  }));
}

const isError = (code: string): code is keyof typeof texts.error =>
  Object.hasOwn(texts.error, code);

/** Why a part could not be read to its end. */
export function partError(note: Schemas["Note"]): string {
  return isError(note.code)
    ? t(`move.error.${note.code}`, { at: note.at, file: note.at })
    : t("move.error.file_unreadable");
}

/** Why a run stopped. The server names a file by its kind. */
export function runError(m: Move): string {
  const code = m.error ?? "unexpected";
  const kind = m.error_detail ?? "";
  const file = platformOf(m.platform)?.files.find((f) => f.kind === kind);
  return t(`move.error.${isError(code) ? code : "unexpected"}`, {
    file: file ? t(file.title) : kind,
    at: kind,
  });
}

/** A refusal of the server in the words of this page, else the admin's own. */
export function moveError(e: unknown, file = ""): string {
  return e instanceof ApiError && isError(e.code)
    ? t(`move.error.${e.code}`, { file, at: "" })
    : errorMessage(e);
}
