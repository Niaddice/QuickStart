import "./styles.css";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  AppData,
  AppSettings,
  DEFAULT_SETTINGS,
  DockEdge,
  PanelStyle,
  ShortcutItem,
} from "./types";

const isTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

let settings: AppSettings = { ...DEFAULT_SETTINGS };
let items: ShortcutItem[] = [];
let visible = true;
let isFullscreen = false;
let settingsOpen = false;
let dragHover = false;
let draggingItemId: string | null = null;
let ctxMenu: { id: string; x: number; y: number } | null = null;

const root = document.getElementById("app")!;

function fallbackIconSvg(kind: string): string {
  switch (kind) {
    case "folder":
      return `<svg viewBox="0 0 24 24" width="17" height="17" fill="currentColor"><path d="M3 6a2 2 0 012-2h5l2 2h7a2 2 0 012 2v10a2 2 0 01-2 2H5a2 2 0 01-2-2V6z"/></svg>`;
    case "shortcut":
      return `<svg viewBox="0 0 24 24" width="17" height="17" fill="currentColor"><path d="M14 3h7v7h-2V6.4l-9.3 9.3-1.4-1.4L17.6 5H14V3zM5 5h6v2H7v10h10v-4h2v6H5V5z"/></svg>`;
    case "file":
      return `<svg viewBox="0 0 24 24" width="17" height="17" fill="currentColor"><path d="M6 2h8l5 5v15H6V2zm7 1.5V8h4.5L13 3.5z"/></svg>`;
    default:
      return `<svg viewBox="0 0 24 24" width="17" height="17" fill="currentColor"><path d="M4 4h7v7H4V4zm9 0h7v7h-7V4zM4 13h7v7H4v-7zm9 0h7v7h-7v-7z"/></svg>`;
  }
}

function escapeHtml(str: string): string {
  return str
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function applyCssVars(): void {
  const docEl = document.documentElement;
  docEl.style.setProperty("--cols", String(settings.cols));
  docEl.style.setProperty("--rows", String(settings.rows));
}

async function saveSettings(patch: Partial<AppSettings>): Promise<void> {
  settings = { ...settings, ...patch };
  applyCssVars();
  render();
  if (isTauri) {
    try {
      settings = await invoke<AppSettings>("update_settings", { settings });
      applyCssVars();
      render();
    } catch (err) {
      console.error("update_settings failed:", err);
    }
  }
}

async function toggleSettings(open: boolean): Promise<void> {
  settingsOpen = open;
  ctxMenu = null;
  if (open) visible = true;
  if (isTauri) {
    await invoke("set_settings_open", { open });
  }
  render();
}

async function launchItem(id: string): Promise<void> {
  if (!isTauri) return;
  try {
    await invoke("launch_shortcut", { id });
  } catch (err) {
    console.error("launch_shortcut failed:", err);
  }
}

async function deleteItem(id: string): Promise<void> {
  ctxMenu = null;
  if (isTauri) {
    items = await invoke<ShortcutItem[]>("remove_item", { id });
  } else {
    items = items.filter((i) => i.id !== id);
  }
  render();
}

async function commitReorder(fromId: string, toId: string): Promise<void> {
  if (fromId === toId) return;
  const fromIdx = items.findIndex((i) => i.id === fromId);
  const toIdx = items.findIndex((i) => i.id === toId);
  if (fromIdx === -1 || toIdx === -1) return;

  const next = [...items];
  const [moved] = next.splice(fromIdx, 1);
  next.splice(toIdx, 0, moved);
  items = next;
  render();

  if (isTauri) {
    await invoke("reorder_items", { ids: items.map((i) => i.id) });
  }
}

function renderMainGrid(): string {
  const tilesHtml =
    items.length === 0
      ? `<div class="empty-drop-slot">拖入应用、快捷方式或文件到此处</div>`
      : items
          .map((item) => {
            const iconHtml =
              item.iconPath && isTauri
                ? `<img class="app-icon-img" src="${convertFileSrc(item.iconPath)}" alt="" loading="lazy" decoding="async" />`
                : `<div class="app-icon-fallback" data-kind="${escapeHtml(item.kind)}">${fallbackIconSvg(item.kind)}</div>`;
            return `
              <button
                class="app-tile"
                data-id="${escapeHtml(item.id)}"
                title="${escapeHtml(item.name)}&#10;${escapeHtml(item.path)}"
                draggable="true"
              >
                ${iconHtml}
                <span class="app-name">${escapeHtml(item.name)}</span>
              </button>
            `;
          })
          .join("");

  return `
    <div class="toolbar">
      <div class="drag-grip" id="drag-grip" title="拖动以吸附到屏幕四边">
        <span class="grip-bar"></span>
      </div>
      <button class="icon-btn" id="open-settings-btn" title="设置">
        <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
          <circle cx="12" cy="12" r="3"></circle>
          <path d="M19.4 15a1.65 1.65 0 00.33 1.82l.06.06a2 2 0 01-2.83 2.83l-.06-.06a1.65 1.65 0 00-1.82-.33 1.65 1.65 0 00-1 1.51V21a2 2 0 01-4 0v-.09A1.65 1.65 0 009 19.4a1.65 1.65 0 00-1.82.33l-.06.06a2 2 0 01-2.83-2.83l.06-.06a1.65 1.65 0 00.33-1.82 1.65 1.65 0 00-1.51-1H3a2 2 0 010-4h.09A1.65 1.65 0 004.6 9a1.65 1.65 0 00-.33-1.82l-.06-.06a2 2 0 012.83-2.83l.06.06a1.65 1.65 0 001.82.33H9a1.65 1.65 0 001-1.51V3a2 2 0 014 0v.09a1.65 1.65 0 001 1.51 1.65 1.65 0 001.82-.33l.06-.06a2 2 0 012.83 2.83l-.06.06a1.65 1.65 0 00-.33 1.82V9c.26.6.85 1 1.51 1H21a2 2 0 010 4h-.09c-.66 0-1.25.4-1.51 1z"></path>
        </svg>
      </button>
    </div>
    <div class="apps-grid" id="apps-grid">${tilesHtml}</div>
  `;
}

function renderSettingsView(): string {
  const edges: { key: DockEdge; label: string }[] = [
    { key: "left", label: "左" },
    { key: "right", label: "右" },
    { key: "top", label: "上" },
    { key: "bottom", label: "下" },
  ];

  return `
    <div class="settings-view">
      <div class="settings-header">
        <span>面板设置</span>
        <button class="icon-btn" id="close-settings-btn" title="完成">
          <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2.2">
            <path d="M18 6L6 18M6 6l12 12"/>
          </svg>
        </button>
      </div>

      <div class="setting-row">
        <span class="setting-label">面板样式</span>
        <div class="segmented">
          <button class="seg-btn ${settings.style === "glass" ? "active" : ""}" data-set-style="glass">1. 毛玻璃胶囊</button>
          <button class="seg-btn ${settings.style === "pill" ? "active" : ""}" data-set-style="pill">2. 悬浮灵动岛</button>
        </div>
      </div>

      <div class="setting-row">
        <span class="setting-label">吸附位置（主屏）</span>
        <div class="segmented">
          ${edges
            .map(
              (e) =>
                `<button class="seg-btn ${settings.edge === e.key ? "active" : ""}" data-set-edge="${e.key}">${e.label}</button>`
            )
            .join("")}
        </div>
      </div>

      <div class="setting-row">
        <span class="setting-label">显示行数</span>
        <div class="stepper">
          <button id="rows-dec">-</button>
          <span>${settings.rows}</span>
          <button id="rows-inc">+</button>
        </div>
      </div>

      <div class="setting-row">
        <span class="setting-label">每行应用数</span>
        <div class="stepper">
          <button id="cols-dec">-</button>
          <span>${settings.cols}</span>
          <button id="cols-inc">+</button>
        </div>
      </div>

      <div class="setting-row">
        <span class="setting-label">鼠标移开自动隐藏</span>
        <input class="switch" type="checkbox" id="sw-autohide" ${settings.autoHide ? "checked" : ""} />
      </div>

      <div class="setting-row">
        <span class="setting-label">全屏应用时完全隐藏</span>
        <input class="switch" type="checkbox" id="sw-fullscreen" ${settings.hideInFullscreen ? "checked" : ""} />
      </div>

      <div class="setting-row">
        <span class="setting-label">隐藏时显示边缘提示条</span>
        <input class="switch" type="checkbox" id="sw-indicator" ${settings.showIndicator ? "checked" : ""} />
      </div>
    </div>
  `;
}

function render(): void {
  const ctxHtml = ctxMenu
    ? `<div class="ctx-menu" style="left:${ctxMenu.x}px;top:${ctxMenu.y}px">
         <button class="ctx-item" id="ctx-delete">移除该快捷项</button>
       </div>`
    : "";

  root.innerHTML = `
    <div
      class="stage"
      data-style="${settings.style}"
      data-edge="${settings.edge}"
      data-visible="${visible}"
      data-indicator="${settings.showIndicator}"
      data-fullscreen="${isFullscreen}"
    >
      <div class="edge-indicator"></div>
      <div class="dock-panel ${dragHover ? "drag-over" : ""}" id="dock-panel">
        ${settingsOpen ? renderSettingsView() : renderMainGrid()}
      </div>
      ${ctxHtml}
    </div>
  `;

  bindEvents();
}

function bindEvents(): void {
  const openBtn = document.getElementById("open-settings-btn");
  if (openBtn) {
    openBtn.addEventListener("click", () => toggleSettings(true));
  }

  const closeBtn = document.getElementById("close-settings-btn");
  if (closeBtn) {
    closeBtn.addEventListener("click", () => toggleSettings(false));
  }

  // Drag panel to snap to any of the 4 edges
  const grip = document.getElementById("drag-grip");
  if (grip && isTauri) {
    grip.addEventListener("mousedown", async (e) => {
      if (e.button !== 0) return;
      await invoke("set_dragging", { dragging: true });
      await getCurrentWindow().startDragging();
      settings = await invoke<AppSettings>("snap_window");
      applyCssVars();
      render();
    });
  }

  // Tile click, context menu & internal drag reorder
  document.querySelectorAll<HTMLButtonElement>(".app-tile").forEach((tile) => {
    const id = tile.dataset.id!;
    tile.addEventListener("click", () => {
      ctxMenu = null;
      launchItem(id);
    });
    tile.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      ctxMenu = { id, x: Math.min(e.clientX, window.innerWidth - 124), y: Math.min(e.clientY, window.innerHeight - 40) };
      render();
    });
    tile.addEventListener("dragstart", () => {
      draggingItemId = id;
    });
    tile.addEventListener("dragover", (e) => {
      if (draggingItemId) e.preventDefault();
    });
    tile.addEventListener("drop", (e) => {
      if (draggingItemId) {
        e.preventDefault();
        commitReorder(draggingItemId, id);
        draggingItemId = null;
      }
    });
    tile.addEventListener("dragend", () => {
      draggingItemId = null;
    });
  });

  // Settings controls
  document.querySelectorAll<HTMLButtonElement>("[data-set-style]").forEach((btn) => {
    btn.addEventListener("click", () => {
      saveSettings({ style: btn.dataset.setStyle as PanelStyle });
    });
  });
  document.querySelectorAll<HTMLButtonElement>("[data-set-edge]").forEach((btn) => {
    btn.addEventListener("click", () => {
      saveSettings({ edge: btn.dataset.setEdge as DockEdge });
    });
  });

  document.getElementById("rows-dec")?.addEventListener("click", () => {
    saveSettings({ rows: Math.max(1, settings.rows - 1) });
  });
  document.getElementById("rows-inc")?.addEventListener("click", () => {
    saveSettings({ rows: Math.min(6, settings.rows + 1) });
  });
  document.getElementById("cols-dec")?.addEventListener("click", () => {
    saveSettings({ cols: Math.max(1, settings.cols - 1) });
  });
  document.getElementById("cols-inc")?.addEventListener("click", () => {
    saveSettings({ cols: Math.min(12, settings.cols + 1) });
  });

  document.getElementById("sw-autohide")?.addEventListener("change", (e) => {
    saveSettings({ autoHide: (e.target as HTMLInputElement).checked });
  });
  document.getElementById("sw-fullscreen")?.addEventListener("change", (e) => {
    saveSettings({ hideInFullscreen: (e.target as HTMLInputElement).checked });
  });
  document.getElementById("sw-indicator")?.addEventListener("change", (e) => {
    saveSettings({ showIndicator: (e.target as HTMLInputElement).checked });
  });

  document.getElementById("ctx-delete")?.addEventListener("click", () => {
    if (ctxMenu) deleteItem(ctxMenu.id);
  });
}

window.addEventListener("click", (e) => {
  if (ctxMenu && !(e.target as HTMLElement).closest(".ctx-menu")) {
    ctxMenu = null;
    render();
  }
});

async function init(): Promise<void> {
  if (isTauri) {
    const data = await invoke<AppData>("get_state");
    settings = data.settings;
    items = data.items;
    visible = !settings.autoHide;

    await listen<boolean>("dock-visibility", (e) => {
      visible = e.payload;
      if (!visible) ctxMenu = null;
      const stage = document.querySelector(".stage");
      if (stage) {
        stage.setAttribute("data-visible", String(visible));
      } else {
        render();
      }
    });

    await listen<boolean>("fullscreen-changed", (e) => {
      isFullscreen = e.payload;
      const stage = document.querySelector(".stage");
      if (stage) {
        stage.setAttribute("data-fullscreen", String(isFullscreen));
      }
    });

    await listen<boolean>("drag-hover", (e) => {
      dragHover = e.payload;
      const panel = document.getElementById("dock-panel");
      if (panel) panel.classList.toggle("drag-over", dragHover);
    });

    await listen<ShortcutItem[]>("items-updated", (e) => {
      items = e.payload;
      render();
    });

    await listen<AppSettings>("settings-updated", (e) => {
      settings = e.payload;
      applyCssVars();
      render();
    });

    await listen<boolean>("open-settings", () => {
      settingsOpen = true;
      visible = true;
      render();
    });
  }

  applyCssVars();
  render();
}

init();
