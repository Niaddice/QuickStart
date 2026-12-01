export type DockEdge = "left" | "right" | "top" | "bottom";
export type PanelStyle = "glass" | "pill";

export interface AppSettings {
  style: PanelStyle;
  edge: DockEdge;
  rows: number;
  cols: number;
  autoHide: boolean;
  hideInFullscreen: boolean;
  hoverDelayMs: number;
  showIndicator: boolean;
  edgeOffsetRatio: number;
}

export interface ShortcutItem {
  id: string;
  name: string;
  path: string;
  args?: string | null;
  iconPath?: string | null;
  iconData?: string | null;
  kind: "app" | "folder" | "file" | "shortcut" | string;
}

export interface AppData {
  settings: AppSettings;
  items: ShortcutItem[];
}

export const DEFAULT_SETTINGS: AppSettings = {
  style: "glass",
  edge: "right",
  rows: 1,
  cols: 6,
  autoHide: true,
  hideInFullscreen: true,
  hoverDelayMs: 120,
  showIndicator: true,
  edgeOffsetRatio: 0.5,
};
