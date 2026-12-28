import { showToast } from "@platform/ui";
import { createSignal } from "solid-js";
import { errorMessage, t } from "../i18n/index.ts";
import { unwrap } from "./api.ts";
import { download } from "./portability.ts";

type Answer = Promise<{ data?: Blob; error?: unknown; response: Response }>;

export function createListExport(request: () => Answer, fallbackName: string) {
  const [busy, setBusy] = createSignal(false);
  const save = async () => {
    setBusy(true);
    try {
      const answer = request();
      const csv = await unwrap(answer);
      const name = (await answer).response.headers.get("content-disposition");
      download(csv, "text/csv;charset=utf-8", name?.match(/filename="(.+)"/)?.[1] ?? fallbackName);
    } catch (err) {
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });
    } finally {
      setBusy(false);
    }
  };
  return { busy, save };
}
