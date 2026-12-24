import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { MouseEvent as ReactMouseEvent } from "react";
import type { Collection, DocumentInfo, DocumentKind, PluginFormatFilter } from "../types";
import { KIND_FILTERS, kindClass, kindLabel } from "../types";
import { useConfirm, usePrompt } from "./ConfirmProvider";

export const MIN_SIDEBAR_WIDTH = 180;
export const MAX_SIDEBAR_WIDTH = 420;
const HOVER_OPEN_DELAY_MS = 80;
const HOVER_CLOSE_DELAY_MS = 260;

interface Props {
  documents: DocumentInfo[];
  collections: Collection[];
  pluginFormats: PluginFormatFilter[];
  activeId: string | null;
  recentIds: string[];
  opening: boolean;
  floating?: boolean;
  open?: boolean;
  width?: number;
  autoCloseOnSelect?: boolean;
  onWidthChange?: (width: number) => void;
  onWidthCommit?: (width: number) => void;
  onOpenChange?: (open: boolean) => void;
  onToggleFloating?: () => void;
  onOpenFiles: () => void;
  onSelect: (doc: DocumentInfo) => void;
  onRemove: (doc: DocumentInfo) => void;
  onRemoveMany: (docs: DocumentInfo[]) => Promise<boolean>;
  onCreateCollection: (name: string, parentId: string | null) => void;
  onRenameCollection: (id: string, name: string) => void;
  onDeleteCollection: (id: string) => void;
  onUpdateDocMeta: (id: string, tags: string[], collectionIds: string[]) => void;
}

interface MenuState {
  kind: "collection" | "row";
  id: string;
  anchor: { left: number; top: number; bottom: number };
}

const MENU_MARGIN = 8;

export function clampPopoverPosition(
  anchor: { left: number; top: number; bottom: number },
  size: { width: number; height: number },
  viewport: { width: number; height: number },
  margin = MENU_MARGIN,
): { left: number; top: number } {
  const left = Math.min(
    Math.max(anchor.left, margin),
    Math.max(margin, viewport.width - size.width - margin),
  );
  const below = anchor.bottom + 2;
  const top =
    below + size.height + margin <= viewport.height
      ? below
      : Math.max(margin, anchor.top - size.height - 2);
  return { left, top };
}

export default function Sidebar({
  documents,
  collections,
  pluginFormats,
  activeId,
  recentIds,
  opening,
  floating = false,
  open = true,
  width = 240,
  autoCloseOnSelect = true,
  onWidthChange,
  onWidthCommit,
  onOpenChange,
  onToggleFloating,
  onOpenFiles,
  onSelect,
  onRemove,
  onRemoveMany,
  onCreateCollection,
  onRenameCollection,
  onDeleteCollection,
  onUpdateDocMeta,
}: Props) {
  const confirm = useConfirm();
  const prompt = usePrompt();
  const [selectedKey, setSelectedKey] = useState("all");
  const [docQuery, setDocQuery] = useState("");
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const [menu, setMenu] = useState<MenuState | null>(null);
  const [menuCollectionsOpen, setMenuCollectionsOpen] = useState(false);
  const [menuPos, setMenuPos] = useState<{ left: number; top: number } | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const sidebarRef = useRef<HTMLElement | null>(null);
  const hoverOpenTimer = useRef<number | null>(null);
  const hoverCloseTimer = useRef<number | null>(null);
  const dragCleanupRef = useRef<(() => void) | null>(null);
  const menuOpenRef = useRef(false);
  menuOpenRef.current = menu !== null;

  const [batchMode, setBatchMode] = useState(false);
  const [batchBusy, setBatchBusy] = useState(false);
  const [selection, setSelection] = useState<Set<string>>(new Set());

  const clearHoverTimers = useCallback(() => {
    if (hoverOpenTimer.current != null) {
      window.clearTimeout(hoverOpenTimer.current);
      hoverOpenTimer.current = null;
    }
    if (hoverCloseTimer.current != null) {
      window.clearTimeout(hoverCloseTimer.current);
      hoverCloseTimer.current = null;
    }
  }, []);

  useEffect(() => {
    return () => {
      clearHoverTimers();
      dragCleanupRef.current?.();
    };
  }, [clearHoverTimers]);

  useEffect(() => {
    setSelection((prev) => {
      if (prev.size === 0) return prev;
      const next = new Set(
        Array.from(prev).filter((id) => documents.some((doc) => doc.id === id)),
      );
      return next.size === prev.size ? prev : next;
    });
  }, [documents]);

  useEffect(() => {
    if (!menu) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        setMenu(null);
        setMenuCollectionsOpen(false);
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [menu]);

  useLayoutEffect(() => {
    if (!menu) {
      setMenuPos(null);
      return;
    }
    const element = menuRef.current;
    if (!element) return;
    setMenuPos(
      clampPopoverPosition(
        menu.anchor,
        { width: element.offsetWidth, height: element.offsetHeight },
        { width: window.innerWidth, height: window.innerHeight },
      ),
    );
  }, [menu, menuCollectionsOpen]);

  const kindCounts = useMemo(() => {
    const counts = new Map<DocumentKind, number>();
    for (const doc of documents) {
      counts.set(doc.kind, (counts.get(doc.kind) ?? 0) + 1);
    }
    return counts;
  }, [documents]);

  const pluginFormatCounts = useMemo(() => {
    const counts = new Map<string, number>();
    for (const format of pluginFormats) {
      counts.set(
        format.key,
        documents.filter((doc) => format.extensions.some((ext) => doc.kind === `plugin:${ext}`))
          .length,
      );
    }
    return counts;
  }, [pluginFormats, documents]);

  const tagCounts = useMemo(() => {
    const counts = new Map<string, number>();
    for (const doc of documents) {
      for (const tag of doc.tags ?? []) {
        counts.set(tag, (counts.get(tag) ?? 0) + 1);
      }
    }
    return Array.from(counts.entries()).sort(
      (a, b) => b[1] - a[1] || a[0].localeCompare(b[0]),
    );
  }, [documents]);

  const descendantIds = (rootId: string): Set<string> => {
    const ids = new Set<string>([rootId]);
    const walk = (parentId: string) => {
      for (const collection of collections) {
        if (collection.parentId === parentId && !ids.has(collection.id)) {
          ids.add(collection.id);
          walk(collection.id);
        }
      }
    };
    walk(rootId);
    return ids;
  };

  const categoryDocs = useMemo(() => {
    if (selectedKey === "recent") {
      return recentIds
        .map((id) => documents.find((doc) => doc.id === id))
        .filter((doc): doc is DocumentInfo => !!doc);
    }
    if (selectedKey.startsWith("col:")) {
      const ids = descendantIds(selectedKey.slice(4));
      return documents.filter((doc) => (doc.collectionIds ?? []).some((id) => ids.has(id)));
    }
    if (selectedKey.startsWith("kind:")) {
      const kind = selectedKey.slice(5) as DocumentKind;
      return documents.filter((doc) => doc.kind === kind);
    }
    if (selectedKey.startsWith("plugin-format:")) {
      const format = pluginFormats.find((entry) => entry.key === selectedKey);
      return format
        ? documents.filter((doc) => format.extensions.some((ext) => doc.kind === `plugin:${ext}`))
        : [];
    }
    if (selectedKey.startsWith("tag:")) {
      const tag = selectedKey.slice(4);
      return documents.filter((doc) => (doc.tags ?? []).includes(tag));
    }
    return documents;
  }, [selectedKey, documents, collections, recentIds, pluginFormats]);

  const filteredDocs = useMemo(() => {
    const needle = docQuery.trim().toLowerCase();
    if (!needle) return categoryDocs;
    return categoryDocs.filter(
      (doc) =>
        doc.title.toLowerCase().includes(needle) ||
        (doc.tags ?? []).some((tag) => tag.toLowerCase().includes(needle)),
    );
  }, [categoryDocs, docQuery]);

  const nodeTitle = useMemo(() => {
    if (selectedKey === "recent") return "最近打开";
    if (selectedKey.startsWith("col:")) {
      return collections.find((collection) => collection.id === selectedKey.slice(4))?.name ?? "收藏夹";
    }
    if (selectedKey.startsWith("kind:")) {
      return KIND_FILTERS.find((filter) => filter.kind === selectedKey.slice(5))?.label ?? "格式";
    }
    if (selectedKey.startsWith("plugin-format:")) {
      return pluginFormats.find((format) => format.key === selectedKey)?.label ?? "格式";
    }
    if (selectedKey.startsWith("tag:")) return `标签：${selectedKey.slice(4)}`;
    return "全部文档";
  }, [selectedKey, collections, pluginFormats]);

  const allSelected =
    filteredDocs.length > 0 && filteredDocs.every((doc) => selection.has(doc.id));

  const toggleSelection = (id: string) => {
    setSelection((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const toggleSelectAll = () => {
    setSelection((prev) => {
      const next = new Set(prev);
      if (filteredDocs.every((doc) => prev.has(doc.id))) {
        for (const doc of filteredDocs) next.delete(doc.id);
      } else {
        for (const doc of filteredDocs) next.add(doc.id);
      }
      return next;
    });
  };

  const exitBatchMode = () => {
    setBatchMode(false);
    setSelection(new Set());
  };

  const removeSelected = async () => {
    const docs = filteredDocs.filter((doc) => selection.has(doc.id));
    if (docs.length === 0 || batchBusy) return;
    setBatchBusy(true);
    try {
      if (await onRemoveMany(docs)) exitBatchMode();
    } finally {
      setBatchBusy(false);
    }
  };

  const toggleExpand = (id: string) => {
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const openMenu = (event: ReactMouseEvent, kind: MenuState["kind"], id: string) => {
    event.stopPropagation();
    event.preventDefault();
    const buttonRect = event.currentTarget.getBoundingClientRect();
    const row = event.currentTarget.closest(".tree-row, .doc-item") ?? event.currentTarget;
    const rowRect = row.getBoundingClientRect();
    const anchor = { left: buttonRect.left, top: rowRect.top, bottom: rowRect.bottom };
    setMenuCollectionsOpen(false);
    setMenu((prev) =>
      prev && prev.kind === kind && prev.id === id ? null : { kind, id, anchor },
    );
  };

  const closeMenu = () => {
    setMenu(null);
    setMenuCollectionsOpen(false);
  };

  const promptCreateCollection = (parentId: string | null) => {
    closeMenu();
    void (async () => {
      const name = await prompt({
        title: parentId ? "新建子收藏夹" : "新建收藏夹",
        placeholder: "请输入收藏夹名称",
        confirmLabel: "创建",
      });
      if (name && name.trim()) {
        onCreateCollection(name.trim(), parentId);
        if (parentId) {
          setExpanded((prev) => new Set(prev).add(parentId));
        }
      }
    })();
  };

  const promptRenameCollection = (collection: Collection) => {
    closeMenu();
    void (async () => {
      const name = await prompt({
        title: "重命名收藏夹",
        defaultValue: collection.name,
        placeholder: "请输入新的收藏夹名称",
        confirmLabel: "保存",
      });
      if (name && name.trim() && name.trim() !== collection.name) {
        onRenameCollection(collection.id, name.trim());
      }
    })();
  };

  const confirmDeleteCollection = (collection: Collection) => {
    closeMenu();
    void (async () => {
      const ok = await confirm({
        title: "删除收藏夹",
        message: `确定删除收藏夹「${collection.name}」吗？其中的文档不会从文库移除。`,
        confirmLabel: "删除",
      });
      if (!ok) return;
      onDeleteCollection(collection.id);
      if (selectedKey === `col:${collection.id}`) setSelectedKey("all");
    })();
  };

  const promptEditTags = (doc: DocumentInfo) => {
    closeMenu();
    void (async () => {
      const input = await prompt({
        title: "编辑文档标签",
        message: "多个标签用逗号分隔，留空保存可清除所有标签。",
        defaultValue: (doc.tags ?? []).join(", "),
        placeholder: "例如：综述, 深度学习, 待精读",
        confirmLabel: "保存",
        allowEmpty: true,
      });
      if (input == null) return;
      const tags = Array.from(
        new Set(
          input
            .split(/[,，]/)
            .map((tag) => tag.trim())
            .filter((tag) => tag.length > 0),
        ),
      );
      onUpdateDocMeta(doc.id, tags, doc.collectionIds ?? []);
    })();
  };

  const toggleDocCollection = (doc: DocumentInfo, collectionId: string) => {
    const current = doc.collectionIds ?? [];
    const next = current.includes(collectionId)
      ? current.filter((id) => id !== collectionId)
      : [...current, collectionId];
    onUpdateDocMeta(doc.id, doc.tags ?? [], next);
  };

  const handleSelectDoc = (doc: DocumentInfo) => {
    onSelect(doc);
    if (floating && autoCloseOnSelect) {
      clearHoverTimers();
      onOpenChange?.(false);
    }
  };

  const handleHoverZoneEnter = () => {
    if (!floating || open) return;
    clearHoverTimers();
    hoverOpenTimer.current = window.setTimeout(() => {
      hoverOpenTimer.current = null;
      onOpenChange?.(true);
    }, HOVER_OPEN_DELAY_MS);
  };

  const handleHoverZoneLeave = () => {
    if (hoverOpenTimer.current != null) {
      window.clearTimeout(hoverOpenTimer.current);
      hoverOpenTimer.current = null;
    }
  };

  const handleSidebarMouseEnter = () => {
    if (!floating) return;
    if (hoverCloseTimer.current != null) {
      window.clearTimeout(hoverCloseTimer.current);
      hoverCloseTimer.current = null;
    }
  };

  const handleSidebarMouseLeave = () => {
    if (!floating || !open) return;
    clearHoverTimers();
    hoverCloseTimer.current = window.setTimeout(() => {
      hoverCloseTimer.current = null;
      if (menuOpenRef.current) return;
      if (document.querySelector(".modal-overlay")) return;
      const active = document.activeElement;
      if (
        active &&
        sidebarRef.current?.contains(active) &&
        ["INPUT", "SELECT", "TEXTAREA"].includes(active.tagName)
      ) {
        return;
      }
      onOpenChange?.(false);
    }, HOVER_CLOSE_DELAY_MS);
  };

  const handleResizeStart = (event: ReactMouseEvent) => {
    if (!onWidthChange) return;
    event.preventDefault();
    const startX = event.clientX;
    const startWidth = width;
    let latestWidth = startWidth;
    let collapsed = false;

    const cleanup = () => {
      dragCleanupRef.current = null;
      window.removeEventListener("mousemove", handleMove);
      window.removeEventListener("mouseup", handleUp);
      document.body.style.cursor = "";
      document.body.style.userSelect = "";
    };
    const handleMove = (ev: MouseEvent) => {
      const next = startWidth + (ev.clientX - startX);
      if (next < MIN_SIDEBAR_WIDTH - 36 && onOpenChange) {
        collapsed = true;
        cleanup();
        onOpenChange(false);
        return;
      }
      latestWidth = Math.min(MAX_SIDEBAR_WIDTH, Math.max(MIN_SIDEBAR_WIDTH, Math.round(next)));
      onWidthChange(latestWidth);
    };
    const handleUp = () => {
      cleanup();
      if (!collapsed && latestWidth !== startWidth) {
        onWidthCommit?.(latestWidth);
      }
    };
    dragCleanupRef.current = cleanup;
    window.addEventListener("mousemove", handleMove);
    window.addEventListener("mouseup", handleUp);
    document.body.style.cursor = "col-resize";
    document.body.style.userSelect = "none";
  };

  const renderCollectionNode = (collection: Collection, depth: number): JSX.Element => {
    const children = collections.filter((item) => item.parentId === collection.id);
    const isOpen = expanded.has(collection.id);
    const key = `col:${collection.id}`;
    return (
      <div key={collection.id}>
        <div
          className={`tree-row${selectedKey === key ? " selected" : ""}`}
          style={{ paddingLeft: `${6 + depth * 14}px` }}
          onClick={() => setSelectedKey(key)}
        >
          <span
            className="tree-caret"
            onClick={(event) => {
              event.stopPropagation();
              if (children.length > 0) toggleExpand(collection.id);
            }}
          >
            {children.length > 0 ? (isOpen ? "▾" : "▸") : ""}
          </span>
          <span className="tree-label">{collection.name}</span>
          <button
            type="button"
            className="tree-menu-btn"
            title="收藏夹操作"
            aria-label={`收藏夹「${collection.name}」操作`}
            onClick={(event) => openMenu(event, "collection", collection.id)}
          >
            ⋯
          </button>
        </div>
        {isOpen && children.map((child) => renderCollectionNode(child, depth + 1))}
      </div>
    );
  };

  const rootCollections = collections.filter((collection) => collection.parentId == null);
  const menuCollection =
    menu?.kind === "collection" ? collections.find((item) => item.id === menu.id) ?? null : null;
  const menuDoc = menu?.kind === "row" ? documents.find((doc) => doc.id === menu.id) ?? null : null;

  const sidebarClasses = [
    "sidebar",
    floating ? "sidebar-floating" : "sidebar-docked",
    open ? "sidebar-open" : "sidebar-closed",
  ].join(" ");

  return (
    <>
      {floating && !open && (
        <div
          className="sidebar-hover-zone"
          onMouseEnter={handleHoverZoneEnter}
          onMouseLeave={handleHoverZoneLeave}
        >
          <button
            type="button"
            className="sidebar-edge-tab"
            aria-label="展开侧边栏"
            title="移入或点击展开侧边栏 (Ctrl+B)"
            onClick={() => {
              clearHoverTimers();
              onOpenChange?.(true);
            }}
          >
            <span aria-hidden="true">›</span>
          </button>
        </div>
      )}

      {floating && open && (
        <div
          className="sidebar-floating-backdrop"
          aria-hidden="true"
          onClick={() => {
            clearHoverTimers();
            onOpenChange?.(false);
          }}
        />
      )}

      <aside
        ref={sidebarRef}
        className={sidebarClasses}
        style={{ width }}
        aria-label="文献库侧边栏"
        aria-hidden={!open}
        onMouseEnter={handleSidebarMouseEnter}
        onMouseLeave={handleSidebarMouseLeave}
      >
        <div className="sidebar-header">
          <div className="sidebar-header-top">
            <h1 className="app-name">ScholaRust</h1>
            <div className="sidebar-header-actions">
              {onToggleFloating && (
                <button
                  type="button"
                  className={`sidebar-icon-btn${floating ? " active" : ""}`}
                  onClick={onToggleFloating}
                  title={floating ? "固定侧边栏（退出悬浮模式）" : "切换为悬浮侧边栏"}
                  aria-label={floating ? "固定侧边栏" : "切换为悬浮侧边栏"}
                  aria-pressed={floating}
                >
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                    {floating ? (
                      <>
                        <rect x="3" y="4" width="18" height="16" rx="2" />
                        <line x1="9" y1="4" x2="9" y2="20" />
                      </>
                    ) : (
                      <>
                        <rect x="3" y="4" width="18" height="16" rx="2" />
                        <rect x="5" y="6" width="6" height="12" rx="1" fill="currentColor" opacity="0.22" />
                        <line x1="11" y1="6" x2="11" y2="18" />
                      </>
                    )}
                  </svg>
                </button>
              )}
              {onOpenChange && (
                <button
                  type="button"
                  className="sidebar-icon-btn"
                  onClick={() => {
                    clearHoverTimers();
                    onOpenChange(false);
                  }}
                  title="收起侧边栏 (Ctrl+B)"
                  aria-label="收起侧边栏"
                >
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                    <polyline points="15 18 9 12 15 6" />
                  </svg>
                </button>
              )}
            </div>
          </div>
          <button type="button" className="btn btn-primary open-btn" onClick={onOpenFiles} disabled={opening}>
            {opening ? "正在打开…" : "打开文件"}
          </button>
        </div>

        <nav className="nav-tree" aria-label="文献分类">
          <div
            className={`tree-row${selectedKey === "all" ? " selected" : ""}`}
            onClick={() => setSelectedKey("all")}
          >
            <span className="tree-caret" />
            <span className="tree-label">全部文档</span>
            <span className="count-badge">{documents.length}</span>
          </div>
          <div
            className={`tree-row${selectedKey === "recent" ? " selected" : ""}`}
            onClick={() => setSelectedKey("recent")}
          >
            <span className="tree-caret" />
            <span className="tree-label">最近打开</span>
            {recentIds.length > 0 && (
              <span className="count-badge">
                {recentIds.filter((id) => documents.some((d) => d.id === id)).length}
              </span>
            )}
          </div>

          <div className="tree-group">
            <div className="tree-group-header">
              <span>收藏夹</span>
              <button
                type="button"
                className="tree-add-btn"
                title="新建收藏夹"
                aria-label="新建收藏夹"
                onClick={() => promptCreateCollection(null)}
              >
                +
              </button>
            </div>
            {rootCollections.length === 0 && <div className="empty-hint">暂无收藏夹</div>}
            {rootCollections.map((collection) => renderCollectionNode(collection, 0))}
          </div>

          <div className="tree-group">
            <div className="tree-group-header">
              <span>按格式</span>
            </div>
            <div className="kind-filter">
              <select
                value={
                  selectedKey.startsWith("kind:")
                    ? selectedKey.slice(5)
                    : selectedKey.startsWith("plugin-format:")
                      ? selectedKey
                      : ""
                }
                onChange={(event) => {
                  const value = event.target.value;
                  if (!value) setSelectedKey("all");
                  else if (value.startsWith("plugin-format:")) setSelectedKey(value);
                  else setSelectedKey(`kind:${value}`);
                }}
                title="按文档格式筛选"
                aria-label="按文档格式筛选"
              >
                <option value="">全部格式（{documents.length}）</option>
                {KIND_FILTERS.map((filter) => (
                  <option key={filter.kind} value={filter.kind}>
                    {filter.label}（{kindCounts.get(filter.kind) ?? 0}）
                  </option>
                ))}
                {pluginFormats.map((format) => (
                  <option key={format.key} value={format.key}>
                    {format.label}（{pluginFormatCounts.get(format.key) ?? 0}）
                  </option>
                ))}
              </select>
            </div>
          </div>

          <div className="tree-group">
            <div className="tree-group-header">
              <span>标签</span>
            </div>
            {tagCounts.length === 0 && <div className="empty-hint">暂无标签</div>}
            {tagCounts.map(([tag, count]) => (
              <div
                key={tag}
                className={`tree-row${selectedKey === `tag:${tag}` ? " selected" : ""}`}
                onClick={() => setSelectedKey(`tag:${tag}`)}
              >
                <span className="tree-caret" />
                <span className="tree-label">{tag}</span>
                <span className="count-badge">{count}</span>
              </div>
            ))}
          </div>
        </nav>

        <div className="doc-list">
          <div className="doc-list-header">
            <span>
              {nodeTitle} · {filteredDocs.length}
            </span>
            <button
              type="button"
              className="btn btn-small"
              onClick={() => (batchMode ? exitBatchMode() : setBatchMode(true))}
              disabled={!batchMode && filteredDocs.length === 0}
            >
              {batchMode ? "完成" : "批量处理"}
            </button>
          </div>
          {documents.length > 0 && (
            <div className="sidebar-filter-wrap">
              <input
                type="text"
                className="sidebar-filter-input"
                value={docQuery}
                onChange={(event) => setDocQuery(event.target.value)}
                placeholder="筛选标题或标签…"
                aria-label="筛选文档列表"
              />
              {docQuery && (
                <button
                  type="button"
                  className="sidebar-filter-clear"
                  onClick={() => setDocQuery("")}
                  title="清空筛选"
                  aria-label="清空筛选"
                >
                  ×
                </button>
              )}
            </div>
          )}
          {batchMode && (
            <div className="batch-bar">
              <label className="popover-check">
                <input type="checkbox" checked={allSelected} onChange={toggleSelectAll} />
                <span>全选</span>
              </label>
              <span className="batch-count">已选 {selection.size}</span>
              <button
                type="button"
                className="btn btn-small btn-danger"
                onClick={() => void removeSelected()}
                disabled={selection.size === 0 || batchBusy}
              >
                {batchBusy ? <span className="spinner" /> : `移除所选（${selection.size}）`}
              </button>
            </div>
          )}
          {filteredDocs.length === 0 && (
            <div className="empty-hint">
              {docQuery.trim() ? "未找到匹配的文档" : "此分类下暂无文档"}
            </div>
          )}
          {filteredDocs.map((doc) => {
            const checked = selection.has(doc.id);
            return (
              <div
                key={doc.id}
                className={`doc-item${doc.id === activeId ? " active" : ""}${
                  batchMode && checked ? " checked" : ""
                }`}
                onClick={() => (batchMode ? toggleSelection(doc.id) : handleSelectDoc(doc))}
                title={`${doc.title}\n${doc.path}`}
              >
                {batchMode && (
                  <input
                    type="checkbox"
                    className="doc-check"
                    checked={checked}
                    onChange={() => toggleSelection(doc.id)}
                    onClick={(event) => event.stopPropagation()}
                  />
                )}
                <span className={kindClass(doc.kind)}>{kindLabel(doc.kind)}</span>
                <span className="doc-title">{doc.title}</span>
                <span className="doc-tags">
                  {(doc.tags ?? []).slice(0, 3).map((tag) => (
                    <span key={tag} className="tag-chip">
                      {tag}
                    </span>
                  ))}
                </span>
                {!batchMode && (
                  <button
                    type="button"
                    className="tree-menu-btn doc-menu-btn"
                    title="文档操作"
                    aria-label={`文档《${doc.title}》操作`}
                    onClick={(event) => openMenu(event, "row", doc.id)}
                  >
                    ⋯
                  </button>
                )}
              </div>
            );
          })}
        </div>

        {open && onWidthChange && (
          <div
            className="sidebar-resize-handle"
            title="拖动调整侧边栏宽度，拖到最窄自动收起"
            onMouseDown={handleResizeStart}
          />
        )}
      </aside>

      {menu && (
        <>
          <div
            className="popover-backdrop"
            onClick={closeMenu}
            onContextMenu={(event) => {
              event.preventDefault();
              closeMenu();
            }}
          />
          <div
            className="popover-menu"
            ref={menuRef}
            role="menu"
            onMouseEnter={handleSidebarMouseEnter}
            style={menuPos ? { left: menuPos.left, top: menuPos.top } : { visibility: "hidden" }}
          >
            {menu.kind === "collection" && menuCollection && (
              <>
                <button
                  type="button"
                  role="menuitem"
                  className="popover-item"
                  onClick={() => promptCreateCollection(menuCollection.id)}
                >
                  新建子收藏夹
                </button>
                <button
                  type="button"
                  role="menuitem"
                  className="popover-item"
                  onClick={() => promptRenameCollection(menuCollection)}
                >
                  重命名
                </button>
                <button
                  type="button"
                  role="menuitem"
                  className="popover-item danger"
                  onClick={() => confirmDeleteCollection(menuCollection)}
                >
                  删除
                </button>
              </>
            )}
            {menu.kind === "collection" && !menuCollection && (
              <div className="empty-hint">收藏夹不存在</div>
            )}
            {menu.kind === "row" && menuDoc && (
              <>
                <button
                  type="button"
                  role="menuitem"
                  className="popover-item"
                  onClick={(event) => {
                    event.stopPropagation();
                    setMenuCollectionsOpen((prev) => !prev);
                  }}
                >
                  添加到收藏夹 {menuCollectionsOpen ? "▾" : "▸"}
                </button>
                {menuCollectionsOpen && (
                  <div className="popover-sublist">
                    {collections.length === 0 && <div className="empty-hint">暂无收藏夹</div>}
                    {collections.map((collection) => (
                      <label key={collection.id} className="popover-check">
                        <input
                          type="checkbox"
                          checked={(menuDoc.collectionIds ?? []).includes(collection.id)}
                          onChange={() => toggleDocCollection(menuDoc, collection.id)}
                        />
                        <span>{collection.name}</span>
                      </label>
                    ))}
                  </div>
                )}
                <button
                  type="button"
                  role="menuitem"
                  className="popover-item"
                  onClick={() => promptEditTags(menuDoc)}
                >
                  编辑标签
                </button>
                <button
                  type="button"
                  role="menuitem"
                  className="popover-item danger"
                  onClick={() => {
                    closeMenu();
                    onRemove(menuDoc);
                  }}
                >
                  从文库移除
                </button>
              </>
            )}
            {menu.kind === "row" && !menuDoc && <div className="empty-hint">文档不存在</div>}
          </div>
        </>
      )}
    </>
  );
}
