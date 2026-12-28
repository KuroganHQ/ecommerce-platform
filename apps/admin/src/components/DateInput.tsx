import { controlClass, FormGroup } from "@platform/ui";
import { createUniqueId } from "solid-js";

export function DateInput(props: {
  label: string;
  value: string;
  min?: string;
  max?: string;
  required?: boolean;
  errorId?: string;
  class?: string;
  onChange: (v: string) => void;
}) {
  const id = createUniqueId();
  return (
    <FormGroup class={props.class ?? "w-40"} label={props.label} for={id}>
      <input
        id={id}
        type="date"
        class={controlClass}
        value={props.value}
        min={props.min}
        max={props.max}
        required={props.required}
        aria-invalid={props.errorId ? true : undefined}
        aria-describedby={props.errorId}
        onChange={(e) => props.onChange(e.currentTarget.value)}
      />
    </FormGroup>
  );
}
