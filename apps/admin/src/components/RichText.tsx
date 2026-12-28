/**
 * Minimal rich text editor for product/category descriptions: a `contenteditable` region with
 * a toolbar (bold, italic, headings, lists, link). HTML is sanitized with DOMPurify on load,
 * paste and every change, limited to what descriptions need; the API sanitizes again
 * (`ammonia`) and stays the trust boundary. `execCommand` is deprecated but universally
 * supported and has no replacement for this use; a full editor (Tiptap/ProseMirror, ~150 kB)
 * is disproportionate here.
 */
import { Icon, type IconName, labelClass } from "@platform/ui";
import DOMPurify from "dompurify";
import { createEffect, createSignal, createUniqueId, For, onCleanup, onMount } from "solid-js";
import { t } from "../i18n/index.ts";

const ALLOWED = {
  ALLOWED_TAGS: ["p", "br", "strong", "b", "em", "i", "h2", "h3", "ul", "ol", "li", "a"],
  ALLOWED_ATTR: ["href"],
};

export function sanitizeHtml(html: string): string {
  return DOMPurify.sanitize(html, ALLOWED);
}

type Command = {
  id: string;
  label: () => string;
  icon: IconName;
  run: () => void;
  state?: () => boolean;
};

export function RichText(props: {
  label: string;
  value: string;
  onChange: (html: string) => void;
}) {
  const id = createUniqueId();
  let area!: HTMLDivElement;
  const [active, setActive] = createSignal<Record<string, boolean>>({});

  const exec = (cmd: string, arg?: string) => {
    area.focus();
    document.execCommand(cmd, false, arg);
    emit();
  };
  const block = (tag: string) => {
    const current = document.queryCommandValue("formatBlock").toLowerCase();
    exec("formatBlock", current === tag ? "p" : tag);
  };

  const commands: Command[] = [
    {
      id: "bold",
      label: () => t("rte.bold"),
      icon: "bold",
      run: () => exec("bold"),
      state: () => document.queryCommandState("bold"),
    },
    {
      id: "italic",
      label: () => t("rte.italic"),
      icon: "italic",
      run: () => exec("italic"),
      state: () => document.queryCommandState("italic"),
    },
    {
      id: "h2",
      label: () => t("rte.heading"),
      icon: "heading-2",
      run: () => block("h2"),
      state: () => document.queryCommandValue("formatBlock").toLowerCase() === "h2",
    },
    {
      id: "h3",
      label: () => t("rte.subheading"),
      icon: "heading-3",
      run: () => block("h3"),
      state: () => document.queryCommandValue("formatBlock").toLowerCase() === "h3",
    },
    {
      id: "ul",
      label: () => t("rte.bulletList"),
      icon: "list-bullet",
      run: () => exec("insertUnorderedList"),
      state: () => document.queryCommandState("insertUnorderedList"),
    },
    {
      id: "ol",
      label: () => t("rte.numberedList"),
      icon: "list-numbered",
      run: () => exec("insertOrderedList"),
      state: () => document.queryCommandState("insertOrderedList"),
    },
    {
      id: "link",
      label: () => t("rte.link"),
      icon: "link",
      run: () => {
        const url = window.prompt(t("rte.linkPrompt"), "https://");
        if (url === null) return;
        if (url.trim() === "") exec("unlink");
        else if (/^(https?:|mailto:)/i.test(url.trim())) exec("createLink", url.trim());
      },
    },
    {
      id: "clear",
      label: () => t("rte.clear"),
      icon: "clear-format",
      run: () => exec("removeFormat"),
    },
  ];

  const refreshState = () => {
    if (!area.contains(document.getSelection()?.anchorNode ?? null)) return;
    setActive(Object.fromEntries(commands.map((c) => [c.id, c.state?.() ?? false])));
  };

  const emit = () => {
    props.onChange(sanitizeHtml(area.innerHTML));
    refreshState();
  };

  // Reordering blocks or removing an FAQ row reuses this editor with another value.
  // Avoid touching the DOM for our own input event so typing keeps its selection.
  createEffect(() => {
    const html = sanitizeHtml(props.value);
    if (area && sanitizeHtml(area.innerHTML) !== html) area.innerHTML = html;
  });

  onMount(() => {
    area.innerHTML = sanitizeHtml(props.value);
    document.addEventListener("selectionchange", refreshState);
    onCleanup(() => document.removeEventListener("selectionchange", refreshState));
  });

  const onPaste = (e: ClipboardEvent) => {
    e.preventDefault();
    const html = e.clipboardData?.getData("text/html");
    if (html) {
      document.execCommand("insertHTML", false, sanitizeHtml(html));
    } else {
      document.execCommand("insertText", false, e.clipboardData?.getData("text/plain") ?? "");
    }
    emit();
  };

  const onKeyDown = (e: KeyboardEvent) => {
    if (!(e.ctrlKey || e.metaKey)) return;
    const key = e.key.toLowerCase();
    if (key === "b" || key === "i") {
      e.preventDefault();
      exec(key === "b" ? "bold" : "italic");
    }
  };

  return (
    <div class="flex flex-col gap-2">
      <span id={`${id}-label`} class={labelClass}>
        {props.label}
      </span>
      <div class="overflow-hidden rounded-md border border-input bg-control hover:border-input-hover focus-within:border-heading focus-within:outline-2 focus-within:outline-ring">
        <div
          role="toolbar"
          aria-label={t("rte.toolbar")}
          aria-controls={id}
          class="flex flex-wrap gap-0.5 border-b border-border bg-subtle p-1"
        >
          <For each={commands}>
            {(c) => (
              <button
                type="button"
                class="grid h-control-sm min-w-control-sm place-items-center rounded-sm text-muted-foreground
                  hover:bg-muted hover:text-heading aria-pressed:bg-primary aria-pressed:text-primary-foreground"
                aria-label={c.label()}
                title={c.label()}
                aria-pressed={c.state ? (active()[c.id] ?? false) : undefined}
                // Keep the text selection in the editor while clicking.
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => c.run()}
              >
                <Icon name={c.icon} size={16} />
              </button>
            )}
          </For>
        </div>
        {/* biome-ignore lint/a11y/useSemanticElements: rich text needs contenteditable, not <textarea> */}
        <div
          ref={area}
          id={id}
          role="textbox"
          aria-multiline="true"
          aria-labelledby={`${id}-label`}
          tabIndex={0}
          contentEditable
          class="prose-admin min-h-32 px-3 py-2 text-sm text-foreground outline-none"
          onInput={emit}
          onPaste={onPaste}
          onKeyDown={onKeyDown}
        />
      </div>
    </div>
  );
}
