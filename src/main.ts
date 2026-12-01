import "./styles.css";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  AppData,
  AppSettings,
  DEFAULT_SETTINGS,
  PanelStyle,
  ShortcutItem,
} from "./types";

const isTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
const viewParam =
  typeof window !== "undefined"
    ? new URLSearchParams(window.location.search).get("view")
    : null;
const isSettingsWindow = viewParam === "settings";
const isMenuWindow = viewParam === "menu";

const IMAGE_EXT_RE = /\.(png|jpe?g|webp|gif|bmp|heic|heif|tiff?|ico|avif)$/i;
function isImagePath(path: string): boolean {
  return IMAGE_EXT_RE.test(path);
}

interface ContextMenuPayload {
  id: string;
  name: string;
  style: PanelStyle;
  edge: string;
  revealLabel: string;
}
let activeMenuPayload: ContextMenuPayload | null = null;
let menuCloseTimer: number | null = null;

let settings: AppSettings = { ...DEFAULT_SETTINGS };
let items: ShortcutItem[] = [];
let visible = true;
let isFullscreen = false;
let settingsOpen = false;
let panelAnimClass: "" | "anim-dock-in" | "anim-droplet-snap" = "";
let isCustomDragging = false;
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

  // Update settings controls in-place so switches & segmented buttons animate smoothly without DOM teardown
  if (isSettingsWindow) {
    document.querySelectorAll<HTMLButtonElement>("[data-set-style]").forEach((btn) => {
      btn.classList.toggle("active", btn.dataset.setStyle === settings.style);
    });
    const rowsVal = document.getElementById("rows-val");
    if (rowsVal) rowsVal.textContent = String(settings.rows);
    const colsVal = document.getElementById("cols-val");
    if (colsVal) colsVal.textContent = String(settings.cols);
  } else {
    render();
  }

  if (isTauri) {
    try {
      settings = await invoke<AppSettings>("update_settings", { settings });
      applyCssVars();
    } catch (err) {
      console.error("update_settings failed:", err);
    }
  }
}

function bindSettingsEvents(container: ParentNode): void {
  container.querySelector("#close-settings-btn")?.addEventListener("click", () => {
    toggleSettings(false);
  });

  container.querySelectorAll<HTMLButtonElement>("[data-set-style]").forEach((btn) => {
    btn.addEventListener("click", () => {
      saveSettings({ style: btn.dataset.setStyle as PanelStyle });
    });
  });

  container.querySelector("#rows-dec")?.addEventListener("click", () => {
    saveSettings({ rows: Math.max(1, settings.rows - 1) });
  });
  container.querySelector("#rows-inc")?.addEventListener("click", () => {
    saveSettings({ rows: Math.min(6, settings.rows + 1) });
  });
  container.querySelector("#cols-dec")?.addEventListener("click", () => {
    saveSettings({ cols: Math.max(1, settings.cols - 1) });
  });
  container.querySelector("#cols-inc")?.addEventListener("click", () => {
    saveSettings({ cols: Math.min(12, settings.cols + 1) });
  });

  container.querySelector("#sw-autohide")?.addEventListener("change", (e) => {
    saveSettings({ autoHide: (e.target as HTMLInputElement).checked });
  });
  container.querySelector("#sw-fullscreen")?.addEventListener("change", (e) => {
    saveSettings({ hideInFullscreen: (e.target as HTMLInputElement).checked });
  });
  container.querySelector("#sw-indicator")?.addEventListener("change", (e) => {
    saveSettings({ showIndicator: (e.target as HTMLInputElement).checked });
  });
}

let closeTimer: number | null = null;
function playSettingsWindowOpen(open: boolean): void {
  const popoverEl = document.getElementById("settings-popover");
  const stageEl = document.querySelector<HTMLElement>(".settings-stage");
  if (stageEl) {
    stageEl.dataset.edge = settings.edge;
  }
  if (!popoverEl) return;

  if (closeTimer !== null) {
    window.clearTimeout(closeTimer);
    closeTimer = null;
  }

  if (open) {
    popoverEl.classList.remove("anim-popover-out", "anim-popover-in", "is-hidden");
    void popoverEl.offsetWidth;
    popoverEl.classList.add("anim-popover-in");
  } else {
    popoverEl.classList.remove("anim-popover-in");
    popoverEl.classList.add("anim-popover-out");
    closeTimer = window.setTimeout(async () => {
      closeTimer = null;
      popoverEl.classList.add("is-hidden");
      popoverEl.classList.remove("anim-popover-out");
      if (isTauri) {
        await invoke("finish_close_settings");
      }
    }, 165);
  }
}

async function toggleSettings(open: boolean): Promise<void> {
  if (isSettingsWindow) {
    if (!open) {
      playSettingsWindowOpen(false);
    }
    return;
  }

  ctxMenu = null;
  document.getElementById("hover-tooltip")?.classList.remove("visible");
  settingsOpen = open;
  document.getElementById("open-settings-btn")?.classList.toggle("active", settingsOpen);

  if (isTauri) {
    await invoke("set_settings_open", { open });
  }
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
  const tilesHtml = items
    .map((item) => {
      const iconSrc = item.iconData || (item.iconPath && isTauri ? convertFileSrc(item.iconPath) : null);
      const isThumb = isImagePath(item.path);
      const fallbackHtml = `<div class="app-icon-fallback" data-kind="${escapeHtml(item.kind)}">${fallbackIconSvg(item.kind)}</div>`;
      const iconHtml = iconSrc
        ? `<img class="app-icon-img ${isThumb ? "is-thumb" : ""}" src="${iconSrc}" alt="${escapeHtml(item.name)}" decoding="async" />`
        : fallbackHtml;
      return `
        <button
          class="app-tile"
          data-id="${escapeHtml(item.id)}"
          data-name="${escapeHtml(item.name)}"
          data-kind="${escapeHtml(item.kind)}"
          draggable="true"
        >
          ${iconHtml}
        </button>
      `;
    })
    .join("");

  const dividerHtml =
    settings.style === "glass" && items.length > 0
      ? `<div class="panel-divider"></div>`
      : "";

  return `
    <div class="drag-grip" id="drag-grip" data-tooltip="拖动切换边缘">
      <span class="grip-bar"></span>
    </div>
    ${items.length > 0 ? `<div class="apps-grid" id="apps-grid">${tilesHtml}</div>` : ""}
    ${dividerHtml}
    <button class="add-slot-btn" id="add-slot-btn" data-tooltip="添加应用或文件">+</button>
    <button class="icon-btn settings-trigger ${settingsOpen ? "active" : ""}" id="open-settings-btn" data-tooltip="面板设置">
      <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
        <circle cx="12" cy="12" r="3"></circle>
        <path d="M19.4 15a1.65 1.65 0 00.33 1.82l.06.06a2 2 0 01-2.83 2.83l-.06-.06a1.65 1.65 0 00-1.82-.33 1.65 1.65 0 00-1 1.51V21a2 2 0 01-4 0v-.09A1.65 1.65 0 009 19.4a1.65 1.65 0 00-1.82.33l-.06.06a2 2 0 01-2.83-2.83l.06-.06a1.65 1.65 0 00.33-1.82 1.65 1.65 0 00-1.51-1H3a2 2 0 010-4h.09A1.65 1.65 0 004.6 9a1.65 1.65 0 00-.33-1.82l-.06-.06a2 2 0 012.83-2.83l.06.06a1.65 1.65 0 001.82.33H9a1.65 1.65 0 001-1.51V3a2 2 0 014 0v.09a1.65 1.65 0 001 1.51 1.65 1.65 0 001.82-.33l.06-.06a2 2 0 012.83 2.83l-.06.06a1.65 1.65 0 00-.33 1.82V9c.26.6.85 1 1.51 1H21a2 2 0 010 4h-.09c-.66 0-1.25.4-1.51 1z"></path>
      </svg>
    </button>
  `;
}

function renderSettingsView(): string {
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
        <span class="setting-label">显示行数</span>
        <div class="stepper">
          <button id="rows-dec">-</button>
          <span id="rows-val">${settings.rows}</span>
          <button id="rows-inc">+</button>
        </div>
      </div>

      <div class="setting-row">
        <span class="setting-label">每行应用数</span>
        <div class="stepper">
          <button id="cols-dec">-</button>
          <span id="cols-val">${settings.cols}</span>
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

function closeMenuWindowAnimated(): void {
  const card = document.getElementById("ctx-popover");
  if (!card) {
    if (isTauri) invoke("finish_close_context_menu");
    return;
  }
  if (menuCloseTimer !== null) {
    window.clearTimeout(menuCloseTimer);
    menuCloseTimer = null;
  }
  card.classList.remove("anim-menu-in");
  card.classList.add("anim-menu-out");
  menuCloseTimer = window.setTimeout(async () => {
    menuCloseTimer = null;
    card.classList.add("is-hidden");
    card.classList.remove("anim-menu-out");
    if (isTauri) {
      await invoke("finish_close_context_menu");
    }
  }, 115);
}

function renderMenuWindow(payload?: ContextMenuPayload | null): void {
  const p = payload ?? activeMenuPayload;
  const style = p?.style ?? settings.style;
  const edge = p?.edge ?? settings.edge;
  const revealLabel = p?.revealLabel ?? "打开位置";

  root.innerHTML = `
    <div class="menu-stage" data-style="${style}" data-edge="${edge}">
      <div class="ctx-popover ${p ? "anim-menu-in" : "is-hidden"}" id="ctx-popover">
        <button class="ctx-action-btn" data-action="open">
          <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
            <path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"></path>
            <polyline points="15 3 21 3 21 9"></polyline>
            <line x1="10" y1="14" x2="21" y2="3"></line>
          </svg>
          <span>打开</span>
        </button>
        <button class="ctx-action-btn" data-action="reveal">
          <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
            <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"></path>
          </svg>
          <span>${escapeHtml(revealLabel)}</span>
        </button>
        <div class="ctx-divider"></div>
        <button class="ctx-action-btn danger" data-action="remove">
          <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
            <polyline points="3 6 5 6 21 6"></polyline>
            <path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"></path>
            <path d="M10 11v6M14 11v6"></path>
          </svg>
          <span>移除</span>
        </button>
      </div>
    </div>
  `;

  const stage = document.querySelector(".menu-stage");
  stage?.addEventListener("mousedown", (e) => {
    if (e.target === stage) {
      closeMenuWindowAnimated();
    }
  });

  document.querySelectorAll<HTMLButtonElement>(".ctx-action-btn").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const action = btn.dataset.action;
      if (!action || !activeMenuPayload) return;
      const targetId = activeMenuPayload.id;
      if (isTauri) {
        await invoke("execute_context_menu_action", { action, id: targetId });
      }
    });
  });
}

function renderSettingsWindow(): void {
  root.innerHTML = `
    <div class="settings-stage" data-edge="${settings.edge}">
      <div class="settings-popover is-hidden" id="settings-popover">
        ${renderSettingsView()}
      </div>
    </div>
  `;
  const stage = document.querySelector(".settings-stage");
  stage?.addEventListener("mousedown", (e) => {
    if (e.target === stage) {
      toggleSettings(false);
    }
  });
  const popover = document.getElementById("settings-popover");
  if (popover) bindSettingsEvents(popover);
}

function render(): void {
  if (isSettingsWindow) {
    renderSettingsWindow();
    return;
  }

  const ctxHtml = ctxMenu
    ? `<div class="ctx-menu" style="left:${ctxMenu.x}px;top:${ctxMenu.y}px">
         <button class="ctx-item" id="ctx-delete">移除</button>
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
      data-settings="${settingsOpen}"
    >
      <div class="edge-indicator"></div>
      <div class="dock-panel ${dragHover ? "drag-over" : ""} ${panelAnimClass}" id="dock-panel">
        ${renderMainGrid()}
      </div>
      <div class="hover-tooltip" id="hover-tooltip"></div>
      ${ctxHtml}
    </div>
  `;

  bindEvents();
}

let currentHoveredTarget: HTMLElement | null = null;

function showTooltipForElement(target: HTMLElement | null): void {
  const tooltipEl = document.getElementById("hover-tooltip");
  if (!tooltipEl) return;

  if (!target || settingsOpen || !visible) {
    if (currentHoveredTarget) {
      currentHoveredTarget.classList.remove("is-hovered");
      currentHoveredTarget = null;
    }
    tooltipEl.classList.remove("visible");
    return;
  }

  if (currentHoveredTarget && currentHoveredTarget !== target) {
    currentHoveredTarget.classList.remove("is-hovered");
  }
  currentHoveredTarget = target;
  target.classList.add("is-hovered");

  const label = target.dataset.name || target.dataset.tooltip || "";
  if (!label) {
    tooltipEl.classList.remove("visible");
    return;
  }

  const stageRect = document.querySelector(".stage")?.getBoundingClientRect();
  const rect = target.getBoundingClientRect();
  if (!stageRect) return;

  const wasVisible = tooltipEl.classList.contains("visible");
  if (!wasVisible) {
    tooltipEl.classList.add("no-pos-transition");
  }

  tooltipEl.textContent = label;
  tooltipEl.style.left = "";
  tooltipEl.style.right = "";
  tooltipEl.style.top = "";
  tooltipEl.style.bottom = "";

  if (settings.edge === "right") {
    tooltipEl.style.right = `${Math.round(stageRect.right - rect.left + 10)}px`;
    tooltipEl.style.top = `${Math.round(rect.top + rect.height / 2)}px`;
  } else if (settings.edge === "left") {
    tooltipEl.style.left = `${Math.round(rect.right - stageRect.left + 10)}px`;
    tooltipEl.style.top = `${Math.round(rect.top + rect.height / 2)}px`;
  } else if (settings.edge === "top") {
    const cx = Math.max(56, Math.min(stageRect.width - 56, rect.left - stageRect.left + rect.width / 2));
    tooltipEl.style.left = `${Math.round(cx)}px`;
    tooltipEl.style.top = `${Math.round(rect.bottom - stageRect.top + 8)}px`;
  } else {
    const cx = Math.max(56, Math.min(stageRect.width - 56, rect.left - stageRect.left + rect.width / 2));
    tooltipEl.style.left = `${Math.round(cx)}px`;
    tooltipEl.style.bottom = `${Math.round(stageRect.bottom - rect.top + 8)}px`;
  }

  if (!wasVisible) {
    void tooltipEl.offsetWidth;
    tooltipEl.classList.remove("no-pos-transition");
  }
  tooltipEl.classList.add("visible");
}

function updateHoverFromPoint(x: number, y: number): void {
  if (settingsOpen || !visible) {
    showTooltipForElement(null);
    return;
  }
  const el = document.elementFromPoint(x, y) as HTMLElement | null;
  const target = el?.closest<HTMLElement>(".app-tile, .add-slot-btn, .icon-btn, .drag-grip") ?? null;
  if (target !== currentHoveredTarget) {
    showTooltipForElement(target);
  }
}

function bindEvents(): void {
  const openBtn = document.getElementById("open-settings-btn");
  if (openBtn) {
    openBtn.addEventListener("click", () => toggleSettings(!settingsOpen));
  }

  const addBtn = document.getElementById("add-slot-btn");
  if (addBtn && isTauri) {
    addBtn.addEventListener("click", async () => {
      try {
        items = await invoke<ShortcutItem[]>("pick_and_add_targets");
        render();
      } catch (err) {
        console.error("pick_and_add_targets failed:", err);
      }
    });
  }

  const closeBtn = document.getElementById("close-settings-btn");
  if (closeBtn) {
    closeBtn.addEventListener("click", () => toggleSettings(false));
  }

  // Custom 60Hz drag from grip or any empty panel surface:
  // Expands a square transparent canvas centered on the panel (0px jump) and sets the
  // CSS rotation pivot to the exact mouse grab point so Top <-> Left/Right rotates around the cursor!
  const panelEl = document.getElementById("dock-panel");
  if (panelEl && isTauri) {
    panelEl.addEventListener("mousedown", async (e) => {
      if (e.button !== 0 || settingsOpen) return;
      const target = e.target as HTMLElement;
      if (target.closest("button, input, .app-tile, .ctx-menu")) return;
      e.preventDefault();
      showTooltipForElement(null);

      const rect = panelEl.getBoundingClientRect();
      const pivotX = Math.max(0, Math.min(rect.width, e.clientX - rect.left));
      const pivotY = Math.max(0, Math.min(rect.height, e.clientY - rect.top));
      panelEl.style.setProperty("--pivot-x", `${pivotX.toFixed(1)}px`);
      panelEl.style.setProperty("--pivot-y", `${pivotY.toFixed(1)}px`);
      panelEl.style.setProperty("--drag-rot", "0deg");
      panelEl.style.setProperty("--drag-rot-inv", "0deg");

      const stage = document.querySelector<HTMLElement>(".stage");
      isCustomDragging = true;
      await invoke("start_custom_drag");
      if (isCustomDragging && stage) {
        stage.dataset.dragging = "true";
      }
    });
  }

  const hideTooltip = () => {
    showTooltipForElement(null);
  };

  // Native mouseenter/mouseleave fallback (e.g. non-Tauri preview or focused window)
  document.querySelectorAll<HTMLElement>(".add-slot-btn, .icon-btn, .drag-grip").forEach((el) => {
    el.addEventListener("mouseenter", () => showTooltipForElement(el));
    el.addEventListener("mouseleave", hideTooltip);
  });

  // Fallback to crisp vector icon if an image ever fails to decode
  document.querySelectorAll<HTMLImageElement>(".app-icon-img").forEach((img) => {
    img.addEventListener("error", () => {
      const tile = img.closest<HTMLElement>(".app-tile");
      const kind = tile?.dataset.kind || "app";
      const fallback = document.createElement("div");
      fallback.className = "app-icon-fallback";
      fallback.dataset.kind = kind;
      fallback.innerHTML = fallbackIconSvg(kind);
      img.replaceWith(fallback);
    });
  });

  // Tile click, hover name tooltip, context menu & internal drag reorder
  document.querySelectorAll<HTMLButtonElement>(".app-tile").forEach((tile) => {
    const id = tile.dataset.id!;
    tile.addEventListener("mouseenter", () => showTooltipForElement(tile));
    tile.addEventListener("mouseleave", hideTooltip);
    tile.addEventListener("click", () => {
      hideTooltip();
      ctxMenu = null;
      launchItem(id);
    });
    tile.addEventListener("contextmenu", async (e) => {
      e.preventDefault();
      hideTooltip();
      if (isTauri) {
        await invoke("show_item_context_menu", { id });
      } else {
        ctxMenu = { id, x: Math.min(e.clientX, window.innerWidth - 124), y: Math.min(e.clientY, window.innerHeight - 40) };
        render();
      }
    });
    tile.addEventListener("dragstart", () => {
      draggingItemId = id;
      hideTooltip();
      tile.classList.add("is-dragging-item");
    });
    tile.addEventListener("dragover", (e) => {
      if (draggingItemId && draggingItemId !== id) {
        e.preventDefault();
        tile.classList.add("is-drop-target");
      }
    });
    tile.addEventListener("dragleave", () => {
      tile.classList.remove("is-drop-target");
    });
    tile.addEventListener("drop", (e) => {
      tile.classList.remove("is-drop-target");
      if (draggingItemId) {
        e.preventDefault();
        commitReorder(draggingItemId, id);
        draggingItemId = null;
      }
    });
    tile.addEventListener("dragend", () => {
      draggingItemId = null;
      tile.classList.remove("is-dragging-item");
      document.querySelectorAll(".is-drop-target").forEach((el) => el.classList.remove("is-drop-target"));
    });
  });

  // Bind settings controls if rendered initially
  const popoverEl = document.getElementById("settings-popover");
  if (popoverEl) {
    bindSettingsEvents(popoverEl);
  }

  document.getElementById("ctx-delete")?.addEventListener("click", () => {
    if (ctxMenu) deleteItem(ctxMenu.id);
  });
}

window.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    if (isMenuWindow) {
      closeMenuWindowAnimated();
    } else if (isSettingsWindow || settingsOpen) {
      toggleSettings(false);
    }
  }
});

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

    if (isMenuWindow) {
      renderMenuWindow(null);

      await listen<ContextMenuPayload>("context-menu-open", (e) => {
        if (menuCloseTimer !== null) {
          window.clearTimeout(menuCloseTimer);
          menuCloseTimer = null;
        }
        activeMenuPayload = e.payload;
        renderMenuWindow(activeMenuPayload);
      });

      await listen<boolean>("context-menu-close", () => {
        closeMenuWindowAnimated();
      });
      return;
    }

    if (isSettingsWindow) {
      applyCssVars();
      renderSettingsWindow();

      await listen<AppSettings>("settings-updated", (e) => {
        settings = e.payload;
        applyCssVars();
        const stageEl = document.querySelector<HTMLElement>(".settings-stage");
        if (stageEl) stageEl.dataset.edge = settings.edge;
        document.querySelectorAll<HTMLButtonElement>("[data-set-style]").forEach((btn) => {
          btn.classList.toggle("active", btn.dataset.setStyle === settings.style);
        });
        const rowsVal = document.getElementById("rows-val");
        if (rowsVal) rowsVal.textContent = String(settings.rows);
        const colsVal = document.getElementById("cols-val");
        if (colsVal) colsVal.textContent = String(settings.cols);
        const swAuto = document.getElementById("sw-autohide") as HTMLInputElement | null;
        if (swAuto) swAuto.checked = settings.autoHide;
        const swFs = document.getElementById("sw-fullscreen") as HTMLInputElement | null;
        if (swFs) swFs.checked = settings.hideInFullscreen;
        const swInd = document.getElementById("sw-indicator") as HTMLInputElement | null;
        if (swInd) swInd.checked = settings.showIndicator;
      });

      await listen<boolean>("settings-panel-open", (e) => {
        playSettingsWindowOpen(e.payload);
      });
      return;
    }

    await listen<{ edge: string | null; strength: number; rotateDeg: number }>("drag-tension", (e) => {
      if (!isCustomDragging) return;
      const stage = document.querySelector<HTMLElement>(".stage");
      const panel = document.getElementById("dock-panel");
      if (!stage || !panel) return;
      const { edge, strength, rotateDeg } = e.payload;
      const deg = rotateDeg || 0;
      panel.style.setProperty("--drag-rot", `${deg}deg`);
      panel.style.setProperty("--drag-rot-inv", `${-deg}deg`);
      panel.classList.toggle("is-drag-rotated", deg !== 0);

      if (edge && strength > 0.01) {
        stage.dataset.tensionEdge = edge;
        panel.style.setProperty("--tension", strength.toFixed(3));
        panel.classList.add("is-tension-pulling");
      } else {
        delete stage.dataset.tensionEdge;
        panel.style.setProperty("--tension", "0");
        panel.classList.remove("is-tension-pulling");
      }
    });

    await listen<string>("dock-snapped", () => {
      isCustomDragging = false;
      const stage = document.querySelector<HTMLElement>(".stage");
      const panel = document.getElementById("dock-panel");
      if (stage) {
        delete stage.dataset.tensionEdge;
        delete stage.dataset.dragging;
      }
      if (panel) {
        panel.style.setProperty("--tension", "0");
        panel.style.setProperty("--drag-rot", "0deg");
        panel.style.setProperty("--drag-rot-inv", "0deg");
        panel.classList.remove(
          "is-tension-pulling",
          "is-drag-rotated",
          "anim-dock-in",
          "anim-droplet-snap"
        );
        void panel.offsetWidth;
        panel.classList.add("anim-droplet-snap");
        panel.addEventListener(
          "animationend",
          () => panel.classList.remove("anim-droplet-snap"),
          { once: true }
        );
      }
    });

    await listen<[number, number] | null>("dock-cursor", (e) => {
      if (e.payload) {
        updateHoverFromPoint(e.payload[0], e.payload[1]);
      } else {
        showTooltipForElement(null);
      }
    });

    await listen<boolean>("dock-visibility", (e) => {
      visible = e.payload;
      if (!visible) {
        ctxMenu = null;
        showTooltipForElement(null);
        document
          .getElementById("dock-panel")
          ?.classList.remove("anim-dock-in", "anim-droplet-snap", "is-tension-pulling");
      }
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
      const prevEdge = settings.edge;
      const prevStyle = settings.style;
      const next = e.payload;
      settings = next;
      applyCssVars();

      const stage = document.querySelector<HTMLElement>(".stage");
      // Smoothly transition style/indicator in-place on the live dock without tearing down DOM
      if (stage && prevEdge === next.edge && prevStyle !== next.style) {
        stage.dataset.style = next.style;
        stage.dataset.indicator = String(next.showIndicator);
        // Divider only exists in glass mode, so update divider smoothly
        render();
        return;
      }

      if (prevEdge !== next.edge) {
        panelAnimClass = "anim-droplet-snap";
        render();
        panelAnimClass = "";
        const panel = document.getElementById("dock-panel");
        panel?.addEventListener(
          "animationend",
          () => panel.classList.remove("anim-droplet-snap"),
          { once: true }
        );
      } else {
        render();
      }
    });

    await listen<boolean>("settings-open-changed", (e) => {
      settingsOpen = e.payload;
      const stage = document.querySelector<HTMLElement>(".stage");
      if (stage) stage.dataset.settings = String(settingsOpen);
      document.getElementById("open-settings-btn")?.classList.toggle("active", settingsOpen);
    });
  }

  applyCssVars();
  render();
}

init();
