// Lucide icons (ISC).

import {
  Archive,
  ArrowLeft,
  Banknote,
  Blocks,
  Bold,
  Bookmark,
  Box,
  Building2,
  ChartColumn,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ChevronUp,
  CircleAlert,
  CircleCheck,
  CircleX,
  Copy,
  CornerDownRight,
  CreditCard,
  Download,
  EllipsisVertical,
  ExternalLink,
  Eye,
  FileText,
  Globe,
  Heading2,
  Heading3,
  History,
  House,
  type IconNode,
  ImagePlus,
  Import,
  Info,
  Italic,
  Link,
  List,
  ListFilter,
  ListOrdered,
  Lock,
  Mail,
  Megaphone,
  Menu,
  MessageSquarePlus,
  Minus,
  Moon,
  Package,
  PanelLeft,
  Pencil,
  Plug,
  Plus,
  Power,
  RefreshCw,
  RemoveFormatting,
  RotateCcw,
  Search,
  SendHorizontal,
  Settings,
  ShieldCheck,
  ShoppingBag,
  Sparkles,
  Star,
  Store,
  Sun,
  Tag,
  Trash2,
  TriangleAlert,
  Unplug,
  Upload,
  UserCog,
  Users,
  X,
} from "lucide";
import { splitProps } from "solid-js";

const nodes = {
  home: House,
  apps: Blocks,
  "list-task": ShoppingBag,
  package: Package,
  tag: Tag,
  bullhorn: Megaphone,
  document: FileText,
  export: Download,
  archive: Archive,
  settings: Settings,
  admin: ShieldCheck,
  "chevron-down": ChevronDown,
  "chevron-right": ChevronRight,
  "chevron-left": ChevronLeft,
  "chevron-up": ChevronUp,
  close: X,
  search: Search,
  check: Check,
  "check-circle": CircleCheck,
  "information-o": Info,
  warning: TriangleAlert,
  error: CircleAlert,
  sidebar: PanelLeft,
  hamburger: Menu,
  history: History,
  ellipsis_v: EllipsisVertical,
  "arrow-left": ArrowLeft,
  plus: Plus,
  "external-link": ExternalLink,
  sun: Sun,
  moon: Moon,
  earth: Globe,
  power: Power,
  lock: Lock,
  user: Users,
  clear: CircleX,
  retry: RefreshCw,
  remove: Trash2,
  pencil: Pencil,
  download: Download,
  upload: Upload,
  filter: ListFilter,
  building: Building2,
  chart: ChartColumn,
  connected: Plug,
  copy: Copy,
  "credit-card": CreditCard,
  "flow-ai": Sparkles,
  import: Import,
  mail: Mail,
  template: Store,
  users: UserCog,
  box: Box,
  banknote: Banknote,
  undo: RotateCcw,
  star: Star,
  bookmark: Bookmark,
  bold: Bold,
  italic: Italic,
  "heading-2": Heading2,
  "heading-3": Heading3,
  "list-bullet": List,
  "list-numbered": ListOrdered,
  link: Link,
  "clear-format": RemoveFormatting,
  minus: Minus,
  image: ImagePlus,
  send: SendHorizontal,
  child: CornerDownRight,
  "new-chat": MessageSquarePlus,
  eye: Eye,
  disconnect: Unplug,
} satisfies Record<string, IconNode>;

export type IconName = keyof typeof nodes;

const markup = (node: IconNode) =>
  node
    .map(([tag, attrs]) => {
      const list = Object.entries(attrs).map(([name, value]) => `${name}="${value}"`);
      return `<${tag} ${list.join(" ")}/>`;
    })
    .join("");

export interface IconProps {
  name: IconName;
  /** Pixel size: 18 (default) beside text, 12 to 16 in dense UI, 20 in the menu, 24 alone. */
  size?: 12 | 14 | 16 | 18 | 20 | 24;
  class?: string;
  /** Accessible name for a meaningful icon. Without it the icon is decorative (aria-hidden). */
  label?: string;
}

/** A Lucide icon drawn in `currentColor`. */
export function Icon(props: IconProps) {
  const [local] = splitProps(props, ["name", "size", "class", "label"]);
  return (
    <svg
      viewBox="0 0 24 24"
      width={local.size ?? 18}
      height={local.size ?? 18}
      fill="none"
      stroke="currentColor"
      stroke-width={2}
      stroke-linecap="round"
      stroke-linejoin="round"
      class={`shrink-0 ${local.class ?? ""}`}
      role={local.label ? "img" : undefined}
      aria-label={local.label}
      aria-hidden={local.label ? undefined : "true"}
      innerHTML={markup(nodes[local.name])}
    />
  );
}
