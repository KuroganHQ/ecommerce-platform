import { Button } from "@platform/ui";
import { t } from "../i18n/index.ts";
import { prepareRequest } from "../lib/assistant.ts";

export function AssistantLink(props: {
  request: string;
  name: string;
  verb?: "write" | "translate";
  nameOnly?: boolean;
  class?: string;
  disabled?: boolean;
  onAsk?: () => void;
}) {
  const verb = () => t(`assistant.${props.verb ?? "write"}`);
  return (
    <Button
      category={props.nameOnly ? "secondary" : "tertiary"}
      size="small"
      icon={props.nameOnly ? undefined : "flow-ai"}
      class={props.class}
      disabled={props.disabled}
      aria-label={`${verb()}: ${props.name}`}
      onClick={() => {
        props.onAsk?.();
        prepareRequest(props.request);
      }}
    >
      {props.nameOnly ? props.name : verb()}
    </Button>
  );
}
