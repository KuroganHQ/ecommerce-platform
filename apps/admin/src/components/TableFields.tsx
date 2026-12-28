import { Button, TextField } from "@platform/ui";
import { Index, Show } from "solid-js";
import { t } from "../i18n/index.ts";
import { changeTable, MAX_COLUMNS, MAX_ROWS, type Table } from "../lib/content-form.ts";

export function TableFields(props: { table: Table; onChange: (table: Table) => void }) {
  const change = (what: Parameters<typeof changeTable>[1]) =>
    props.onChange(changeTable(props.table, what));
  const remove = (label: string, onClick: () => void) => (
    <Button
      category="tertiary"
      size="small"
      iconOnly
      icon="remove"
      aria-label={label}
      title={label}
      onClick={onClick}
    />
  );
  return (
    <>
      <TextField
        label={t("content.tableCaption")}
        description={t("content.tableCaptionHint")}
        maxLength={200}
        value={props.table.caption}
        onChange={(caption) => props.onChange({ ...props.table, caption })}
      />
      <div class="overflow-x-auto">
        <table class="border-separate border-spacing-1">
          <thead>
            <tr>
              <Index each={props.table.columns}>
                {(text, column) => (
                  <th scope="col" class="min-w-36 align-bottom font-normal">
                    <div class="flex items-end gap-1">
                      <TextField
                        class="flex-1"
                        hideLabel
                        label={t("content.tableHeading", { column: column + 1 })}
                        placeholder={t("content.tableHeading", { column: column + 1 })}
                        inputClass="font-semibold"
                        maxLength={200}
                        value={text()}
                        onChange={(text) => change({ row: "header", column, text })}
                      />
                      <Show when={props.table.columns.length > 1}>
                        {remove(t("content.tableRemoveColumn", { column: column + 1 }), () =>
                          change({ removeColumn: column }),
                        )}
                      </Show>
                    </div>
                  </th>
                )}
              </Index>
              <td />
            </tr>
          </thead>
          <tbody>
            <Index each={props.table.rows}>
              {(cells, row) => (
                <tr>
                  <Index each={cells()}>
                    {(text, column) => (
                      <td>
                        <TextField
                          hideLabel
                          label={t("content.tableCell", { row: row + 1, column: column + 1 })}
                          maxLength={200}
                          value={text()}
                          onChange={(text) => change({ row, column, text })}
                        />
                      </td>
                    )}
                  </Index>
                  <td>
                    <Show when={props.table.rows.length > 1}>
                      {remove(t("content.tableRemoveRow", { row: row + 1 }), () =>
                        change({ removeRow: row }),
                      )}
                    </Show>
                  </td>
                </tr>
              )}
            </Index>
          </tbody>
        </table>
      </div>
      <div class="flex flex-wrap gap-2">
        <Button
          icon="plus"
          disabled={props.table.rows.length >= MAX_ROWS}
          onClick={() => change({ addRow: true })}
        >
          {t("content.tableAddRow")}
        </Button>
        <Button
          icon="plus"
          disabled={props.table.columns.length >= MAX_COLUMNS}
          onClick={() => change({ addColumn: true })}
        >
          {t("content.tableAddColumn")}
        </Button>
      </div>
    </>
  );
}
