import {
  autocompletion,
  closeBrackets,
  closeBracketsKeymap,
  completionKeymap,
} from "@codemirror/autocomplete";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import {
  bracketMatching,
  HighlightStyle,
  indentOnInput,
  syntaxHighlighting,
} from "@codemirror/language";
import { type Diagnostic, setDiagnostics } from "@codemirror/lint";
import { EditorState, type Extension } from "@codemirror/state";
import {
  drawSelection,
  EditorView,
  highlightActiveLine,
  highlightActiveLineGutter,
  highlightSpecialChars,
  keymap,
  lineNumbers,
} from "@codemirror/view";
import { tags } from "@lezer/highlight";
import { createEffect, on, onCleanup, onMount } from "solid-js";
import type { Schemas } from "../../../lib/api.ts";
import { languageOf } from "./languages.ts";

export interface Place {
  path: string;
  line: number;
  column: number;
}

const colors = HighlightStyle.define([
  { tag: [tags.keyword, tags.operatorKeyword, tags.modifier], color: "var(--accent-700)" },
  { tag: [tags.string, tags.special(tags.string), tags.regexp], color: "var(--success-700)" },
  { tag: [tags.number, tags.bool, tags.null, tags.atom, tags.unit], color: "var(--warning-700)" },
  { tag: [tags.tagName, tags.typeName, tags.className], color: "var(--error-700)" },
  { tag: [tags.attributeName, tags.propertyName], color: "var(--turn-700)" },
  { tag: [tags.comment, tags.meta], color: "var(--muted-foreground)", fontStyle: "italic" },
  { tag: tags.heading, fontWeight: "600" },
]);

const look = EditorView.theme({
  "&": { height: "100%", color: "var(--foreground)", fontSize: "0.8125rem" },
  "&.cm-focused": { outline: "none" },
  ".cm-scroller": { fontFamily: "var(--font-mono)", lineHeight: "1.6" },
  ".cm-content": { caretColor: "var(--heading)" },
  ".cm-cursor": { borderLeftColor: "var(--heading)" },
  ".cm-gutters": {
    backgroundColor: "var(--background)",
    color: "var(--muted-foreground)",
    border: "none",
  },
  ".cm-activeLine, .cm-activeLineGutter": { backgroundColor: "var(--muted)" },
  "& > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, &.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground":
    { backgroundColor: "var(--selected)" },
  "&.cm-focused .cm-matchingBracket": { backgroundColor: "var(--selected)", outline: "none" },
  ".cm-tooltip": {
    backgroundColor: "var(--card)",
    color: "var(--foreground)",
    border: "1px solid var(--border)",
    borderRadius: "0.625rem",
    overflow: "hidden",
  },
  ".cm-tooltip.cm-tooltip-autocomplete > ul > li[aria-selected]": {
    backgroundColor: "var(--selected)",
    color: "var(--heading)",
  },
  ".cm-diagnostic-error": { borderLeftColor: "var(--error-600)" },
});

function offset(state: EditorState, line: number, column: number): number {
  const at = state.doc.line(Math.min(Math.max(line, 1), state.doc.lines));
  return Math.min(at.from + Math.max(column, 1) - 1, at.to);
}

export function CodeEditor(props: {
  path: string;
  text: string;
  readOnly: boolean;
  wrap: boolean;
  problems: readonly Schemas["CodeProblem"][];
  place: Place | undefined;
  describedBy: string;
  onChange: (text: string) => void;
  onSearch: () => void;
  onSave: () => void;
}) {
  let host!: HTMLDivElement;
  let view: EditorView | undefined;
  let shown = "";
  let gone: Place | undefined;
  const states = new Map<string, { state: EditorState; top: number }>();

  const does = (act: () => void) => () => {
    act();
    return true;
  };
  const always: Extension = [
    lineNumbers(),
    highlightSpecialChars(),
    history(),
    drawSelection(),
    indentOnInput(),
    syntaxHighlighting(colors),
    bracketMatching(),
    closeBrackets(),
    autocompletion(),
    highlightActiveLine(),
    highlightActiveLineGutter(),
    look,
    keymap.of([
      { key: "Mod-f", run: does(() => props.onSearch()), preventDefault: true },
      { key: "Mod-s", run: does(() => props.onSave()), preventDefault: true },
      ...closeBracketsKeymap,
      ...defaultKeymap,
      ...historyKeymap,
      ...completionKeymap,
      indentWithTab,
    ]),
    EditorView.updateListener.of((update) => {
      if (update.docChanged) props.onChange(update.state.doc.toString());
    }),
  ];

  const stateOf = (path: string, text: string, readOnly: boolean) =>
    EditorState.create({
      doc: text,
      extensions: [
        always,
        languageOf(path),
        EditorState.readOnly.of(readOnly),
        EditorView.editable.of(!readOnly),
        props.wrap ? EditorView.lineWrapping : [],
        EditorView.contentAttributes.of({
          tabindex: "0",
          "aria-label": path,
          "aria-describedby": props.describedBy,
          "aria-readonly": String(readOnly),
        }),
      ],
    });

  onMount(() => {
    view = new EditorView({ parent: host });
    createEffect(
      on([() => props.path, () => props.text, () => props.readOnly], ([path, text, readOnly]) => {
        if (!view) return;
        if (path !== shown && shown)
          states.set(shown, { state: view.state, top: view.scrollDOM.scrollTop });
        const known = path === shown ? { state: view.state, top: 0 } : states.get(path);
        const usable =
          known?.state.doc.toString() === text && known.state.readOnly === readOnly && known;
        if (path === shown && usable) return;
        view.setState(usable ? usable.state : stateOf(path, text, readOnly));
        view.scrollDOM.scrollTop = usable ? usable.top : 0;
        shown = path;
      }),
    );
    createEffect(
      on([() => props.problems, () => props.path], ([problems, path]) => {
        if (!view) return;
        const { state } = view;
        const here = problems.flatMap((p): Diagnostic[] => {
          if (p.file !== path || !p.line) return [];
          const line = state.doc.line(Math.min(p.line, state.doc.lines));
          const from = offset(state, p.line, p.column ?? 1);
          return [{ from, to: Math.max(from, line.to), severity: "error", message: p.message }];
        });
        view.dispatch(setDiagnostics(state, here));
      }),
    );
    createEffect(
      on([() => props.place, () => props.path], ([place, path]) => {
        if (!view || !place || place === gone || place.path !== path) return;
        gone = place;
        const at = offset(view.state, place.line, place.column);
        view.dispatch({
          selection: { anchor: at },
          effects: EditorView.scrollIntoView(at, { y: "center" }),
        });
        view.focus();
      }),
    );
  });
  onCleanup(() => view?.destroy());

  return (
    <div
      ref={host}
      class="absolute inset-0 p-0.5 focus-within:outline-2 focus-within:-outline-offset-2 focus-within:outline-ring"
    />
  );
}
