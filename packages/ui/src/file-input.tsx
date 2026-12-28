import { type ComponentProps, createSignal, splitProps } from "solid-js";
import { buttonClass } from "./button.tsx";
import { Icon, type IconName } from "./icon.tsx";

/**
 * A native `<input type="file">` over a button and the chosen file's name, because the
 * browser writes its own button in the language of the browser, not of the page.
 */
export function FileInput(
  props: Omit<ComponentProps<"input">, "type" | "class" | "onChange"> & {
    chooseLabel: string;
    emptyLabel: string;
    icon?: IconName;
    onChange: (file: File | undefined) => void;
    /** Forget the file after `onChange`, so that the same one can be chosen again. */
    reset?: boolean;
  },
) {
  const [own, input] = splitProps(props, [
    "chooseLabel",
    "emptyLabel",
    "icon",
    "onChange",
    "reset",
  ]);
  const [name, setName] = createSignal<string>();
  return (
    <div class="relative flex min-w-0 items-center gap-3 text-sm">
      <input
        type="file"
        {...input}
        class="peer absolute inset-0 z-10 w-full cursor-pointer opacity-0 disabled:cursor-not-allowed"
        onChange={(e) => {
          const file = e.currentTarget.files?.[0];
          if (own.reset) e.currentTarget.value = "";
          else setName(file?.name);
          own.onChange(file);
        }}
      />
      <span
        aria-hidden="true"
        class={buttonClass(
          {},
          "peer-hover:border-input peer-focus-visible:outline-3 peer-focus-visible:outline-offset-2 peer-focus-visible:outline-ring peer-disabled:bg-subtle peer-disabled:text-faint-foreground",
        )}
      >
        <Icon name={own.icon ?? "upload"} />
        {own.chooseLabel}
      </span>
      <span aria-hidden="true" class="truncate text-muted-foreground">
        {name() ?? own.emptyLabel}
      </span>
    </div>
  );
}
