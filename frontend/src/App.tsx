import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type {
  DragEvent as ReactDragEvent,
  MouseEvent as ReactMouseEvent,
  PointerEvent as ReactPointerEvent,
} from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type { DragDropEvent } from "@tauri-apps/api/webview";
import { listen } from "@tauri-apps/api/event";
import type { Event as TauriEvent, UnlistenFn } from "@tauri-apps/api/event";
import Sidebar from "./components/Sidebar";
import { ConfirmProvider, useConfirm } from "./components/ConfirmProvider";
import Toolbar from "./components/Toolbar";
import Reader from "./components/Reader";
import RightPane, { MIN_PANEL_WIDTH } from "./components/RightPane";
import ReadingView from "./components/ReadingView";
import { clampFontSize, nextFontSize } from "./components/readingSettings";
import "./panels";
import { scrollToBlock } from "./panels/readerDom";
import type { PanelContext } from "./panels/registry";
import * as api from "./api";
import { CONTENT_KINDS } from "./structure";
import type {
  DocumentStructure,
  ReadingStructureExtractor,
  StructuredBlock,
  StructureExtractor,
} from "./structure";
import type { OutlineExtractor } from "./outline";
import { normalizeOcrText } from "./ocrText";
import { computeCrop, ocrSourceOf } from "./ocrSelection";
import { resolveUiSettings } from "./types";
import type {
  BlockTranslation,
  Collection,
  DocumentContent,
  DocumentInfo,
  OcrCapture,
  ParagraphExtractor,
  PluginFormatFilter,
  PluginInfo,
  SelectionTranslation,
  ServiceInfo,
  Settings,
  ViewMode,
} from "./types";

const RECENT_KEY = "scholarust.recent-docs";
const ERROR_AUTO_DISMISS_MS = 8000;

interface ReadingCache {
  structure: DocumentStructure;
  translations: Record<number, BlockTranslation>;
}

function loadRecentIds(): string[] {
  try {
    const raw = window.localStorage.getItem(RECENT_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    return Array.isArray(parsed)
      ? parsed.filter((id): id is string => typeof id === "string")
      : [];
  } catch {
    return [];
  }
}

function loadPaneWidth(): number {
  try {
    const raw = window.localStorage.getItem("scholarust.paneWidth");
    const value = raw == null ? NaN : Number(raw);
    return Number.isFinite(value) && value >= MIN_PANEL_WIDTH ? value : 320;
  } catch {
    return 320;
  }
}

function loadZoom(): number {
  try {
    const raw = window.localStorage.getItem("scholarust.reader.zoom");
    const value = raw == null ? NaN : Number(raw);
    return Number.isFinite(value) ? Math.min(3, Math.max(0.5, value)) : 1;
  } catch {
    return 1;
  }
}

function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  const tag = target.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  return (target as HTMLElement).isContentEditable;
}

function AppShell() {
  const [documents, setDocuments] = useState<DocumentInfo[]>([]);
  const [collections, setCollections] = useState<Collection[]>([]);
  const [services, setServices] = useState<ServiceInfo[]>([]);
  const [settings, setSettings] = useState<Settings | null>(null);
  const [plugins, setPlugins] = useState<PluginInfo[]>([]);
  const [activeDoc, setActiveDoc] = useState<DocumentInfo | null>(null);
  const [content, setContent] = useState<DocumentContent | null>(null);
  const [contentLoading, setContentLoading] = useState(false);
  const [mode, setMode] = useState<ViewMode>("original");
  const [structure, setStructure] = useState<DocumentStructure | null>(null);
  const [structureLoading, setStructureLoading] = useState(false);
  const [extractProgress, setExtractProgress] = useState<{ done: number; total: number } | null>(
    null,
  );
  const [blockTranslations, setBlockTranslations] = useState<Record<number, BlockTranslation>>({});
  const [ocr, setOcr] = useState<OcrCapture | null>(null);
  const [batchRunning, setBatchRunning] = useState(false);
  const [selection, setSelection] = useState<SelectionTranslation | null>(null);
  const [selectionText, setSelectionText] = useState<string | null>(null);
  const [activePanelId, setActivePanelId] = useState<string | null>("translate");
  const [opening, setOpening] = useState(false);
  const [documentDragActive, setDocumentDragActive] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [recentIds, setRecentIds] = useState<string[]>(loadRecentIds);
  const [paneWidth, setPaneWidth] = useState(loadPaneWidth);
  const [zoom, setZoom] = useState(loadZoom);
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [liveSidebarWidth, setLiveSidebarWidth] = useState(240);
  const [searchFocusSeq, setSearchFocusSeq] = useState(0);

  const ui = useMemo(() => resolveUiSettings(settings), [settings]);

  const extractorRef = useRef<ParagraphExtractor | null>(null);
  const structureRef = useRef<StructureExtractor | null>(null);
  const readingStructureRef = useRef<ReadingStructureExtractor | null>(null);
  const outlineRef = useRef<OutlineExtractor | null>(null);
  const readerHostRef = useRef<HTMLDivElement>(null);
  const readingHostRef = useRef<HTMLDivElement>(null);
  const readerAreaRef = useRef<HTMLDivElement>(null);
  const centerRef = useRef<HTMLElement>(null);
  const readingCache = useRef(new Map<string, ReadingCache>());
  const activeDocIdRef = useRef<string | null>(null);
  const batchSeq = useRef(0);
  const selectionSeq = useRef(0);
  const lastAutoTranslatedRef = useRef<string | null>(null);
  const readingAbortRef = useRef<AbortController | null>(null);
  const pendingBlockRef = useRef<number | null>(null);
  const openingRef = useRef(false);
  const pendingTakenRef = useRef(false);
  const pendingPathsQueueRef = useRef<string[]>([]);
  const prevFloatingRef = useRef<boolean | null>(null);
  const autoReadingForDocRef = useRef<string | null>(null);
  const errorTimerRef = useRef<number | null>(null);

  const showError = useCallback((message: string) => {
    setError(message);
    if (errorTimerRef.current != null) window.clearTimeout(errorTimerRef.current);
    errorTimerRef.current = window.setTimeout(() => {
      errorTimerRef.current = null;
      setError((current) => (current === message ? null : current));
    }, ERROR_AUTO_DISMISS_MS);
  }, []);

  useEffect(() => {
    return () => {
      if (errorTimerRef.current != null) window.clearTimeout(errorTimerRef.current);
    };
  }, []);

  const confirm = useConfirm();

  const persistRecent = useCallback((ids: string[]) => {
    try {
      window.localStorage.setItem(RECENT_KEY, JSON.stringify(ids));
    } catch {
      /* storage unavailable */
    }
  }, []);

  const markRecent = useCallback(
    (id: string) => {
      setRecentIds((prev) => {
        const next = [id, ...prev.filter((existing) => existing !== id)].slice(0, 30);
        persistRecent(next);
        return next;
      });
    },
    [persistRecent],
  );

  useEffect(() => {
    document.documentElement.dataset.theme = ui.theme;
  }, [ui.theme]);

  useEffect(() => {
    document.title = activeDoc ? `${activeDoc.title} — ScholaRust` : "ScholaRust";
  }, [activeDoc]);

  useEffect(() => {
    setLiveSidebarWidth(ui.sidebarWidth);
  }, [ui.sidebarWidth]);

  useEffect(() => {
    if (!settings) return;
    const prev = prevFloatingRef.current;
    prevFloatingRef.current = ui.sidebarFloating;
    if (prev === null) {
      if (ui.sidebarFloating) setSidebarOpen(false);
      return;
    }
    if (prev !== ui.sidebarFloating) {
      if (ui.sidebarFloating) {
        const focusInsideSidebar = !!document.activeElement?.closest(".sidebar");
        if (!focusInsideSidebar) setSidebarOpen(false);
      } else {
        setSidebarOpen(true);
      }
    }
  }, [settings, ui.sidebarFloating]);

  useEffect(() => {
    let cancelled = false;
    const load = async () => {
      const results = await Promise.allSettled([
        api.getLibrary(),
        api.listServices(),
        api.getSettings(),
        api.listPlugins(),
      ]);
      if (cancelled) return;
      const [library, svc, cfg, plugs] = results;
      if (library.status === "fulfilled") {
        setDocuments(library.value.documents);
        setCollections(library.value.collections);
      }
      if (svc.status === "fulfilled") setServices(svc.value);
      if (cfg.status === "fulfilled") setSettings(cfg.value);
      if (plugs.status === "fulfilled") setPlugins(plugs.value);
      if (results.some((result) => result.status === "rejected")) {
        showError("后端服务未就绪或加载失败，部分功能暂不可用");
      }
    };
    void load();
    return () => {
      cancelled = true;
    };
  }, [showError]);

  const docReadEnabled = plugins.some(
    (plugin) => plugin.enabled && plugin.permissions.docRead,
  );
  useEffect(() => {
    if (!docReadEnabled || !activeDoc || !structure) {
      void api.setPluginDocument(null).catch(() => {});
      return;
    }
    void api
      .setPluginDocument({
        title: activeDoc.title,
        blocks: structure.blocks
          .filter((block) => block.text.trim())
          .map(({ id, kind, text }) => ({ id, kind, text })),
      })
      .catch(() => {});
  }, [activeDoc, structure, docReadEnabled]);

  useEffect(() => {
    activeDocIdRef.current = activeDoc?.id ?? null;
    batchSeq.current++;
    selectionSeq.current++;
    lastAutoTranslatedRef.current = null;
    readingAbortRef.current?.abort();
    readingAbortRef.current = null;
    setBatchRunning(false);
    setSelection(null);
    setSelectionText(null);
    if (!activeDoc) {
      autoReadingForDocRef.current = null;
      setContent(null);
      return;
    }
    let cancelled = false;
    autoReadingForDocRef.current = activeDoc.id;
    setContent(null);
    setMode("original");
    // OCR selection belongs to the document it was started on; a new document
    // starts a fresh session instead of leaving a stale crosshair state.
    setActivePanelId((prev) => (prev === "ocr" ? null : prev));
    setStructure(null);
    pendingBlockRef.current = null;
    setOcr(null);
    setExtractProgress(null);
    setStructureLoading(false);
    setBlockTranslations({});
    setContentLoading(true);
    api
      .getContent(activeDoc.id)
      .then((loaded) => {
        if (!cancelled) setContent(loaded);
      })
      .catch((err) => {
        if (!cancelled) showError(`文档加载失败：${String(err)}`);
      })
      .finally(() => {
        if (!cancelled) setContentLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [activeDoc, showError]);

  const handleSelectDoc = useCallback(
    (doc: DocumentInfo) => {
      setActiveDoc(doc);
      markRecent(doc.id);
    },
    [markRecent],
  );

  const parserExtensions = useMemo(
    () =>
      Array.from(
        new Set(
          plugins
            .filter((plugin) => plugin.enabled)
            .flatMap((plugin) =>
              plugin.contributes.parsers.flatMap((parser) => parser.extensions),
            ),
        ),
      ),
    [plugins],
  );

  // Format categories contributed by enabled parser plugins (e.g. the image
  // plugin adds an "图片" entry to the sidebar's format filter).
  const pluginFormats = useMemo<PluginFormatFilter[]>(
    () =>
      plugins
        .filter((plugin) => plugin.enabled)
        .flatMap((plugin) =>
          plugin.contributes.parsers
            .filter((parser) => parser.extensions.length > 0)
            .map((parser) => ({
              key: `plugin-format:${plugin.name}:${parser.id}`,
              label: parser.label?.trim() || parser.id,
              extensions: parser.extensions.map((extension) => extension.toLowerCase()),
            })),
        ),
    [plugins],
  );

  const magicSniffing = useMemo(
    () =>
      plugins.some(
        (plugin) =>
          plugin.enabled &&
          plugin.contributes.parsers.some((parser) => (parser.magic?.length ?? 0) > 0),
      ),
    [plugins],
  );

  const openPaths = useCallback(
    async (paths: string[]) => {
      if (paths.length === 0) return;
      pendingPathsQueueRef.current.push(...paths);
      if (openingRef.current) return;
      openingRef.current = true;
      setOpening(true);
      try {
        while (pendingPathsQueueRef.current.length > 0) {
          const batch = pendingPathsQueueRef.current.splice(0);
          let last: DocumentInfo | null = null;
          for (const path of batch) {
            try {
              const doc = await api.openDocument(path);
              last = doc;
              setDocuments((prev) =>
                prev.some((existing) => existing.id === doc.id) ? prev : [...prev, doc],
              );
              markRecent(doc.id);
            } catch (err) {
              showError(`打开文件失败：${String(err)}`);
            }
          }
          if (last) setActiveDoc(last);
        }
      } finally {
        openingRef.current = false;
        setOpening(false);
      }
    },
    [markRecent, showError],
  );

  useEffect(() => {
    if (pendingTakenRef.current) return;
    pendingTakenRef.current = true;
    api
      .takePendingFiles()
      .then((paths) => {
        if (Array.isArray(paths) && paths.length > 0) {
          void openPaths(paths);
        }
      })
      .catch(() => {});
  }, [openPaths]);

  const handleOpenFiles = useCallback(async () => {
    let picked: string | string[] | null;
    try {
      picked = await open({
        multiple: true,
        filters: [
          {
            name: "文档",
            extensions: ["pdf", "epub", "docx", "md", "markdown", "txt", ...parserExtensions],
          },
          ...(magicSniffing ? [{ name: "所有文件", extensions: ["*"] }] : []),
        ],
      });
    } catch (err) {
      showError(`打开文件对话框失败：${String(err)}`);
      return;
    }
    if (!picked) return;
    await openPaths(Array.isArray(picked) ? picked : [picked]);
  }, [magicSniffing, openPaths, parserExtensions, showError]);

  useEffect(() => {
    let disposed = false;
    let unlisten: UnlistenFn | undefined;
    void getCurrentWebview()
      .onDragDropEvent((event: TauriEvent<DragDropEvent>) => {
        const payload = event.payload;
        const documentPaths =
          payload.type === "enter" || payload.type === "drop"
            ? payload.paths.filter((path) => !path.toLowerCase().endsWith(".zip"))
            : [];
        if (payload.type === "enter") {
          setDocumentDragActive(documentPaths.length > 0);
        } else if (payload.type === "leave") {
          setDocumentDragActive(false);
        } else if (payload.type === "drop") {
          setDocumentDragActive(false);
          void openPaths(documentPaths);
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [openPaths]);

  const handleDocumentDragEnter = (event: ReactDragEvent<HTMLDivElement>) => {
    if (!Array.from(event.dataTransfer.types).includes("Files")) return;
    const files = Array.from(event.dataTransfer.items)
      .filter((item) => item.kind === "file")
      .map((item) => item.getAsFile())
      .filter((file): file is File => file !== null);
    const onlyPluginPackages =
      files.length > 0 && files.every((file) => file.name.toLowerCase().endsWith(".zip"));
    if (!onlyPluginPackages) setDocumentDragActive(true);
  };

  const handleDocumentDragOver = (event: ReactDragEvent<HTMLDivElement>) => {
    event.preventDefault();
    event.dataTransfer.dropEffect = "copy";
  };

  const handleDocumentDragLeave = (event: ReactDragEvent<HTMLDivElement>) => {
    if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
      setDocumentDragActive(false);
    }
  };

  const handleDocumentDrop = (event: ReactDragEvent<HTMLDivElement>) => {
    event.preventDefault();
    const paths = Array.from(event.dataTransfer.files)
      .map((file) => (file as File & { path?: string }).path)
      .filter(
        (path): path is string =>
          typeof path === "string" && !path.toLowerCase().endsWith(".zip"),
      );
    void openPaths(paths);
  };

  const handleRemove = useCallback(
    async (doc: DocumentInfo) => {
      const ok = await confirm({
        title: "移除文档",
        message: `确定从文库移除《${doc.title}》吗？`,
        confirmLabel: "移除",
      });
      if (!ok) return;
      try {
        await api.removeDocument(doc.id);
        setDocuments((prev) => prev.filter((existing) => existing.id !== doc.id));
        setRecentIds((prev) => {
          const next = prev.filter((id) => id !== doc.id);
          persistRecent(next);
          return next;
        });
        readingCache.current.delete(doc.id);
        setActiveDoc((prev) => (prev && prev.id === doc.id ? null : prev));
      } catch (err) {
        showError(`移除文档失败：${String(err)}`);
      }
    },
    [confirm, persistRecent, showError],
  );

  const handleRemoveMany = useCallback(
    async (docs: DocumentInfo[]) => {
      if (docs.length === 0) return false;
      const ok = await confirm({
        title: "批量移除",
        message: `确定从文库移除所选 ${docs.length} 个文档吗？`,
        confirmLabel: "移除",
      });
      if (!ok) return false;
      const removed = new Set<string>();
      for (const doc of docs) {
        try {
          await api.removeDocument(doc.id);
          removed.add(doc.id);
        } catch (err) {
          showError(`移除《${doc.title}》失败：${String(err)}`);
        }
      }
      if (removed.size === 0) return false;
      setDocuments((prev) => prev.filter((existing) => !removed.has(existing.id)));
      setRecentIds((prev) => {
        const next = prev.filter((id) => !removed.has(id));
        persistRecent(next);
        return next;
      });
      for (const id of removed) readingCache.current.delete(id);
      setActiveDoc((prev) => (prev && removed.has(prev.id) ? null : prev));
      return true;
    },
    [confirm, persistRecent, showError],
  );

  const handleCreateCollection = useCallback(
    async (name: string, parentId: string | null) => {
      try {
        const created = await api.createCollection(name, parentId);
        setCollections((prev) => [...prev, created]);
      } catch (err) {
        showError(`新建收藏夹失败：${String(err)}`);
      }
    },
    [showError],
  );

  const handleRenameCollection = useCallback(
    async (id: string, name: string) => {
      try {
        await api.renameCollection(id, name);
        setCollections((prev) =>
          prev.map((collection) => (collection.id === id ? { ...collection, name } : collection)),
        );
      } catch (err) {
        showError(`重命名收藏夹失败：${String(err)}`);
      }
    },
    [showError],
  );

  const handleDeleteCollection = useCallback(
    async (id: string) => {
      try {
        await api.deleteCollection(id);
        setCollections((prev) => {
          const target = prev.find((collection) => collection.id === id);
          const reparentTo = target?.parentId ?? null;
          return prev
            .filter((collection) => collection.id !== id)
            .map((collection) =>
              collection.parentId === id ? { ...collection, parentId: reparentTo } : collection,
            );
        });
        setDocuments((prev) =>
          prev.map((doc) =>
            (doc.collectionIds ?? []).includes(id)
              ? { ...doc, collectionIds: doc.collectionIds.filter((cid) => cid !== id) }
              : doc,
          ),
        );
      } catch (err) {
        showError(`删除收藏夹失败：${String(err)}`);
      }
    },
    [showError],
  );

  const handleUpdateDocMeta = useCallback(
    async (id: string, tags: string[], collectionIds: string[]) => {
      try {
        const updated = await api.updateDocumentMeta(id, tags, collectionIds);
        setDocuments((prev) => prev.map((doc) => (doc.id === id ? updated : doc)));
        setActiveDoc((prev) => (prev && prev.id === id ? updated : prev));
      } catch (err) {
        showError(`更新文档信息失败：${String(err)}`);
      }
    },
    [showError],
  );

  const updateSettings = useCallback(
    (changes: Partial<Settings>) => {
      setSettings((prev) => {
        if (!prev) return prev;
        const next = { ...prev, ...changes };
        api.setSettings(next).catch((err) => showError(`保存设置失败：${String(err)}`));
        return next;
      });
    },
    [showError],
  );

  const handleSaveSettings = useCallback(
    async (next: Settings): Promise<boolean> => {
      try {
        await api.setSettings(next);
        setSettings(next);
        return true;
      } catch (err) {
        showError(`保存设置失败：${String(err)}`);
        return false;
      }
    },
    [showError],
  );

  const cancelReading = useCallback(() => {
    readingAbortRef.current?.abort();
    readingAbortRef.current = null;
    setStructureLoading(false);
    setExtractProgress(null);
    setMode("original");
  }, []);

  const handleZoomChange = useCallback((next: number) => {
    const clamped = Math.min(3, Math.max(0.5, Math.round(next * 10) / 10));
    setZoom(clamped);
    try {
      window.localStorage.setItem("scholarust.reader.zoom", String(clamped));
    } catch {
      /* storage unavailable */
    }
  }, []);

  const handlePanelWidthChange = useCallback((width: number) => {
    setPaneWidth(width);
    try {
      window.localStorage.setItem("scholarust.paneWidth", String(Math.round(width)));
    } catch {
      /* storage unavailable */
    }
  }, []);

  const startReading = useCallback(async () => {
    const doc = activeDoc;
    if (!doc) return;
    readingAbortRef.current?.abort();
    readingAbortRef.current = null;
    const cached = readingCache.current.get(doc.id);
    if (cached) {
      setStructure(cached.structure);
      setBlockTranslations(cached.translations);
      setExtractProgress(null);
      setStructureLoading(false);
      setMode("reading");
      return;
    }
    const extract = readingStructureRef.current;
    const fallback = structureRef.current;
    if (!extract && !fallback) {
      showError("阅读器尚未就绪，无法解析文档结构");
      return;
    }
    const controller = new AbortController();
    readingAbortRef.current = controller;
    setStructureLoading(true);
    setStructure(null);
    setExtractProgress(null);
    setBlockTranslations({});
    setMode("reading");
    try {
      const parsed = await (extract
        ? extract((done, total) => {
            if (activeDocIdRef.current === doc.id) setExtractProgress({ done, total });
          }, controller.signal)
        : fallback!());
      if (controller.signal.aborted || activeDocIdRef.current !== doc.id) return;
      if (parsed.blocks.length === 0 && !parsed.notice) throw new Error("未解析到可阅读的内容块");
      readingCache.current.set(doc.id, { structure: parsed, translations: {} });
      setStructure(parsed);
    } catch (err) {
      if (controller.signal.aborted) return;
      if (activeDocIdRef.current === doc.id) {
        showError(`阅读模式解析失败：${String(err)}`);
        setMode("original");
      }
    } finally {
      if (readingAbortRef.current === controller) {
        readingAbortRef.current = null;
        if (activeDocIdRef.current === doc.id) {
          setStructureLoading(false);
          setExtractProgress(null);
        }
      }
    }
  }, [activeDoc, showError]);

  useEffect(() => {
    if (
      ui.defaultViewMode !== "reading" ||
      !activeDoc ||
      !content ||
      autoReadingForDocRef.current !== activeDoc.id
    ) {
      return;
    }
    const targetDocId = activeDoc.id;
    let cancelled = false;
    let attempts = 0;
    const tryStart = () => {
      if (cancelled || activeDocIdRef.current !== targetDocId) return;
      if (readingStructureRef.current || structureRef.current || readingCache.current.has(targetDocId)) {
        autoReadingForDocRef.current = null;
        void startReading();
        return;
      }
      if (attempts++ < 25) {
        window.setTimeout(tryStart, 150);
      }
    };
    const timer = window.setTimeout(tryStart, 60);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [activeDoc, content, ui.defaultViewMode, startReading]);

  /** Runs OCR on one selected page region and shows it in the right pane. */
  const handleOcrSelection = useCallback(async (png: string) => {
    setActivePanelId("ocr");
    const image = `data:image/png;base64,${png}`;
    setOcr({ status: "loading", image });
    try {
      const text = await api.ocrImage(png);
      setOcr({ status: "done", image, text: normalizeOcrText(text) });
    } catch (err) {
      setOcr({ status: "error", image, message: String(err) });
    }
  }, []);

  /** Drag-selects a region of a page canvas or image while the OCR panel is open. */
  const handleReaderPointerDown = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>) => {
      if (mode !== "ocr" || event.button !== 0) return;
      const source = ocrSourceOf(event.target as Element);
      if (!source) return;
      const rect = source.element.getBoundingClientRect();
      if (rect.width === 0 || rect.height === 0) return;
      event.preventDefault();

      const startX = event.clientX;
      const startY = event.clientY;
      const marquee = document.createElement("div");
      marquee.className = "ocr-marquee";
      document.body.appendChild(marquee);
      const clampTo = (value: number, min: number, max: number) =>
        Math.min(max, Math.max(min, value));

      const draw = (clientX: number, clientY: number) => {
        const left = clampTo(Math.min(startX, clientX), rect.left, rect.right);
        const top = clampTo(Math.min(startY, clientY), rect.top, rect.bottom);
        const right = clampTo(Math.max(startX, clientX), rect.left, rect.right);
        const bottom = clampTo(Math.max(startY, clientY), rect.top, rect.bottom);
        marquee.style.left = `${left}px`;
        marquee.style.top = `${top}px`;
        marquee.style.width = `${right - left}px`;
        marquee.style.height = `${bottom - top}px`;
        return {
          left: left - rect.left,
          top: top - rect.top,
          width: right - left,
          height: bottom - top,
        };
      };

      const onMove = (moveEvent: PointerEvent) => {
        draw(moveEvent.clientX, moveEvent.clientY);
      };
      const onUp = (upEvent: PointerEvent) => {
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        const box = draw(upEvent.clientX, upEvent.clientY);
        if (box.width < 8 || box.height < 8) {
          marquee.remove();
          return;
        }
        const crop = computeCrop(source.width, source.height, rect.width, rect.height, box);
        const canvas = document.createElement("canvas");
        canvas.width = crop.outW;
        canvas.height = crop.outH;
        const context = canvas.getContext("2d");
        if (!context) {
          marquee.remove();
          return;
        }
        context.drawImage(
          source.element,
          crop.sx,
          crop.sy,
          crop.sw,
          crop.sh,
          0,
          0,
          crop.outW,
          crop.outH,
        );
        const dataUrl = canvas.toDataURL("image/png");
        void handleOcrSelection(dataUrl.slice(dataUrl.indexOf(",") + 1));
        marquee.classList.add("ocr-marquee-done");
        window.setTimeout(() => marquee.remove(), 1200);
      };

      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
    },
    [mode, handleOcrSelection],
  );

  const applyTranslation = useCallback(
    (docId: string, blockId: number, translation: BlockTranslation) => {
      const cached = readingCache.current.get(docId);
      if (!cached) return;
      cached.translations = { ...cached.translations, [blockId]: translation };
      if (activeDocIdRef.current === docId) setBlockTranslations(cached.translations);
    },
    [],
  );

  const translateBlock = useCallback(
    async (block: StructuredBlock) => {
      const docId = activeDoc?.id;
      if (!docId) return;
      applyTranslation(docId, block.id, { status: "loading" });
      try {
        const result = await api.translateText(
          block.text,
          settings?.service || undefined,
          settings?.targetLang || undefined,
        );
        applyTranslation(
          docId,
          block.id,
          result.error
            ? { status: "error", message: result.error, result }
            : { status: "done", result },
        );
      } catch (err) {
        applyTranslation(docId, block.id, { status: "error", message: String(err) });
      }
    },
    [activeDoc, settings, applyTranslation],
  );

  const translateBlockRef = useRef(translateBlock);
  useEffect(() => {
    translateBlockRef.current = translateBlock;
  }, [translateBlock]);

  const translateContent = useCallback(async () => {
    const docId = activeDoc?.id;
    if (!docId || !structure || batchRunning) return;
    const pending = structure.blocks.filter(
      (block) =>
        CONTENT_KINDS.includes(block.kind) &&
        blockTranslations[block.id]?.status !== "done" &&
        blockTranslations[block.id]?.status !== "loading",
    );
    if (pending.length === 0) return;
    const seq = ++batchSeq.current;
    setBatchRunning(true);
    let index = 0;
    const worker = async () => {
      while (index < pending.length && seq === batchSeq.current) {
        const block = pending[index++];
        await translateBlockRef.current(block);
      }
    };
    const concurrency = Math.min(ui.batchConcurrency, pending.length);
    await Promise.all(Array.from({ length: concurrency }, () => worker()));
    if (seq === batchSeq.current) setBatchRunning(false);
  }, [activeDoc, structure, batchRunning, blockTranslations, ui.batchConcurrency]);

  const cancelBatch = useCallback(() => {
    // Bumping the sequence makes every batch worker stop scheduling new blocks;
    // the few in-flight requests finish and their results are kept.
    batchSeq.current++;
    setBatchRunning(false);
  }, []);

  const handleModeChange = useCallback(
    (next: ViewMode) => {
      autoReadingForDocRef.current = null;
      if (next === mode) return;
      // Leaving OCR mode also closes its panel; the panel drives OCR mode.
      if (mode === "ocr" && activePanelId === "ocr") setActivePanelId(null);
      // A translation batch targets the old block ids; stop scheduling.
      batchSeq.current++;
      setBatchRunning(false);
      if (next === "original") {
        cancelReading();
        return;
      }
      readingAbortRef.current?.abort();
      readingAbortRef.current = null;
      setStructureLoading(false);
      setExtractProgress(null);
      if (next === "ocr") setMode("ocr");
      else void startReading();
    },
    [mode, activePanelId, startReading, cancelReading],
  );

  const jumpToBlock = useCallback(
    (blockId: number) => {
      if (mode === "reading" && structure) {
        scrollToBlock(readingHostRef.current, blockId);
        return;
      }
      // From original mode: enter reading mode, then scroll once the structure
      // renders (the pending-block effect below performs the scroll).
      pendingBlockRef.current = blockId;
      void startReading();
    },
    [mode, structure, startReading],
  );

  useEffect(() => {
    if (mode !== "reading" || !structure) return;
    const blockId = pendingBlockRef.current;
    if (blockId == null) return;
    pendingBlockRef.current = null;
    requestAnimationFrame(() =>
      requestAnimationFrame(() => scrollToBlock(readingHostRef.current, blockId)),
    );
  }, [mode, structure]);

  const refreshPlugins = useCallback(async () => {
    try {
      const [plugs, svc, cfg] = await Promise.all([
        api.listPlugins(),
        api.listServices(),
        api.getSettings(),
      ]);
      setPlugins(plugs);
      setServices(svc);
      setSettings(cfg);
    } catch (err) {
      showError(`刷新插件状态失败：${String(err)}`);
    }
  }, [showError]);

  const translateSelectionText = useCallback(
    async (text: string, openPanel = true) => {
      const trimmed = text.trim();
      if (!trimmed) return;
      const seq = ++selectionSeq.current;
      setSelectionText(trimmed);
      if (openPanel) setActivePanelId("translate");
      setSelection({ source: trimmed, status: "loading" });
      const serviceId = settings?.service || undefined;
      const serviceName =
        services.find((service) => service.id === serviceId)?.name ?? serviceId ?? "默认服务";
      try {
        const result = await api.translateText(
          trimmed,
          serviceId,
          settings?.targetLang || undefined,
        );
        if (seq === selectionSeq.current) {
          setSelection({ source: trimmed, status: "done", result, serviceName });
        }
      } catch (err) {
        if (seq === selectionSeq.current) {
          setSelection({ source: trimmed, status: "error", message: String(err) });
        }
      }
    },
    [settings, services],
  );

  const handleReaderSelection = useCallback(
    (rawText: string) => {
      const trimmed = rawText.trim();
      if (!trimmed) return;
      setSelectionText(trimmed);
      if (!ui.autoTranslateSelection) return;
      if (trimmed === lastAutoTranslatedRef.current) return;
      lastAutoTranslatedRef.current = trimmed;
      const shouldOpen = ui.autoOpenTranslatePanel && activePanelId !== "notes";
      void translateSelectionText(trimmed, shouldOpen);
    },
    [
      ui.autoTranslateSelection,
      ui.autoOpenTranslatePanel,
      activePanelId,
      translateSelectionText,
    ],
  );

  const handleReaderMouseUp = useCallback(
    (event: ReactMouseEvent<HTMLDivElement>) => {
      // In OCR mode dragging selects a region for recognition instead of text.
      if (mode === "ocr") return;
      const target = event.target as Element | null;
      if (
        target?.closest(
          "button, input, select, textarea, a, .reading-toolbar, .epub-nav, .reading-notice",
        )
      ) {
        return;
      }
      const text = window.getSelection()?.toString() ?? "";
      if (text.trim()) handleReaderSelection(text);
    },
    [handleReaderSelection, mode],
  );

  const handleSelectPanel = useCallback(
    (id: string) => {
      const next = activePanelId === id ? null : id;
      setActivePanelId(next);
      if (next === "ocr") {
        // Opening the OCR panel arms region selection on the original pages.
        if (activeDoc && content) {
          batchSeq.current++;
          setBatchRunning(false);
          readingAbortRef.current?.abort();
          readingAbortRef.current = null;
          setStructureLoading(false);
          setExtractProgress(null);
          setMode("ocr");
        }
      } else if (mode === "ocr") {
        setMode("original");
      }
    },
    [activePanelId, activeDoc, content, mode],
  );

  const handleOpenPanel = useCallback(
    (id: string) => {
      if (activePanelId !== id) handleSelectPanel(id);
    },
    [activePanelId, handleSelectPanel],
  );

  const handleClosePanel = useCallback(() => {
    if (activePanelId === "ocr") setMode("original");
    setActivePanelId(null);
  }, [activePanelId]);

  useEffect(() => {
    let disposed = false;
    const unlisteners: UnlistenFn[] = [];
    const register = (promise: Promise<UnlistenFn>) => {
      promise
        .then((fn) => {
          if (disposed) fn();
          else unlisteners.push(fn);
        })
        .catch(() => {});
    };

    register(
      listen("open-files", () => {
        api
          .takePendingFiles()
          .then((paths) => {
            if (Array.isArray(paths) && paths.length > 0) {
              void openPaths(paths);
            }
          })
          .catch(() => {});
      }),
    );

    register(
      listen<Settings>("settings-changed", (event) => {
        if (event.payload) setSettings(event.payload);
      }),
    );

    register(
      listen<string>("translate-external-text", (event) => {
        if (typeof event.payload === "string" && event.payload.trim()) {
          void translateSelectionText(event.payload, true);
        }
      }),
    );

    register(
      listen<string>("open-panel", (event) => {
        if (typeof event.payload === "string" && event.payload) {
          setMode((prev) => (prev === "ocr" && event.payload !== "ocr" ? "original" : prev));
          setActivePanelId(event.payload);
        }
      }),
    );

    return () => {
      disposed = true;
      for (const fn of unlisteners) fn();
    };
  }, [openPaths, translateSelectionText]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && ui.sidebarFloating && sidebarOpen) {
        if (!document.querySelector(".modal-overlay")) {
          event.preventDefault();
          setSidebarOpen(false);
        }
        return;
      }
      if (!(event.ctrlKey || event.metaKey) || event.altKey) return;
      const key = event.key.toLowerCase();
      if (key === "b" && !isEditableTarget(event.target)) {
        event.preventDefault();
        setSidebarOpen((prev) => !prev);
      } else if (key === "o") {
        event.preventDefault();
        void handleOpenFiles();
      } else if (key === "f" && activeDoc) {
        event.preventDefault();
        if (activePanelId !== "search") {
          if (mode === "ocr") setMode("original");
          setActivePanelId("search");
        }
        setSearchFocusSeq((seq) => seq + 1);
      } else if (
        activeDoc &&
        content &&
        !isEditableTarget(event.target) &&
        (key === "=" || key === "+" || key === "-" || key === "0")
      ) {
        event.preventDefault();
        if (mode === "reading") {
          const nextSize =
            key === "0"
              ? 17
              : nextFontSize(ui.readingFontSize, key === "-" ? -1 : 1);
          updateSettings({ readingFontSize: clampFontSize(nextSize) });
        } else {
          if (key === "0") handleZoomChange(1);
          else handleZoomChange(zoom + (key === "-" ? -0.1 : 0.1));
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    ui.sidebarFloating,
    ui.readingFontSize,
    sidebarOpen,
    activeDoc,
    content,
    activePanelId,
    mode,
    zoom,
    handleOpenFiles,
    handleZoomChange,
    updateSettings,
  ]);

  useEffect(() => {
    const area = readerAreaRef.current;
    if (!area) return;
    const onWheel = (event: WheelEvent) => {
      if (!event.ctrlKey || !activeDoc || !content) return;
      event.preventDefault();
      const direction = event.deltaY < 0 ? 1 : -1;
      if (mode === "reading") {
        updateSettings({
          readingFontSize: nextFontSize(ui.readingFontSize, direction),
        });
      } else {
        handleZoomChange(zoom + direction * 0.1);
      }
    };
    area.addEventListener("wheel", onWheel, { passive: false });
    return () => area.removeEventListener("wheel", onWheel);
  }, [activeDoc, content, mode, zoom, ui.readingFontSize, handleZoomChange, updateSettings]);

  const getMaxPanelWidth = useCallback(() => {
    const dockedSidebar = !ui.sidebarFloating && sidebarOpen ? liveSidebarWidth : 0;
    const available = window.innerWidth - dockedSidebar - 40 - 360;
    return Math.max(MIN_PANEL_WIDTH, available);
  }, [ui.sidebarFloating, sidebarOpen, liveSidebarWidth]);

  const panelContext = useMemo<PanelContext>(
    () => ({
      document: activeDoc,
      content,
      mode,
      structure,
      blockTranslations,
      extractorRef,
      structureRef,
      outlineRef,
      readerHostRef,
      readingHostRef,
      selection,
      selectionText,
      ocr,
      services,
      settings,
      plugins,
      searchFocusSeq,
      onUpdateSettings: updateSettings,
      onSaveSettings: handleSaveSettings,
      onTranslateSelection: (text: string) => void translateSelectionText(text, true),
      onOpenPanel: handleOpenPanel,
      onRefreshPlugins: refreshPlugins,
      onShowOriginal: () => setMode("original"),
      onJumpToBlock: jumpToBlock,
      onNotify: showError,
    }),
    [
      activeDoc,
      content,
      mode,
      structure,
      blockTranslations,
      selection,
      selectionText,
      ocr,
      services,
      settings,
      plugins,
      searchFocusSeq,
      updateSettings,
      handleSaveSettings,
      translateSelectionText,
      handleOpenPanel,
      refreshPlugins,
      jumpToBlock,
      showError,
    ],
  );

  // Reading mode scrolls the whole reader-area (its toolbar is sticky), so it
  // must NOT use the no-scroll flex layout — that clips the article with no
  // inner scroll container. Only EPUB original mode manages its own layout.
  const noScroll = content?.kind === "epub" && mode === "original";

  return (
    <div
      className="app"
      onDragEnter={handleDocumentDragEnter}
      onDragOver={handleDocumentDragOver}
      onDragLeave={handleDocumentDragLeave}
      onDrop={handleDocumentDrop}
    >
      {documentDragActive && (
        <div className="file-drop-overlay" role="status" aria-live="polite">
          <div className="file-drop-card">
            <span className="file-drop-icon" aria-hidden="true">
              ↓
            </span>
            <strong>松开以打开文档</strong>
            <span>支持 PDF、EPUB、Word、Markdown、文本及已启用插件格式</span>
          </div>
        </div>
      )}
      {error && (
        <div className="error-banner" role="alert">
          <span>{error}</span>
          <button
            type="button"
            className="banner-close"
            onClick={() => setError(null)}
            title="关闭"
            aria-label="关闭错误提示"
          >
            ×
          </button>
        </div>
      )}
      <div className="layout">
        <Sidebar
          documents={documents}
          collections={collections}
          pluginFormats={pluginFormats}
          activeId={activeDoc?.id ?? null}
          recentIds={recentIds}
          opening={opening}
          floating={ui.sidebarFloating}
          open={sidebarOpen}
          width={liveSidebarWidth}
          autoCloseOnSelect={ui.sidebarAutoClose}
          onWidthChange={setLiveSidebarWidth}
          onWidthCommit={(sidebarWidth) => updateSettings({ sidebarWidth })}
          onOpenChange={setSidebarOpen}
          onToggleFloating={() => updateSettings({ sidebarFloating: !ui.sidebarFloating })}
          onOpenFiles={() => void handleOpenFiles()}
          onSelect={handleSelectDoc}
          onRemove={(doc) => void handleRemove(doc)}
          onRemoveMany={(docs) => handleRemoveMany(docs)}
          onCreateCollection={(name, parentId) => void handleCreateCollection(name, parentId)}
          onRenameCollection={(id, name) => void handleRenameCollection(id, name)}
          onDeleteCollection={(id) => void handleDeleteCollection(id)}
          onUpdateDocMeta={(id, tags, collectionIds) =>
            void handleUpdateDocMeta(id, tags, collectionIds)
          }
        />
        <main className="center" ref={centerRef}>
          <Toolbar
            title={activeDoc?.title ?? null}
            services={services}
            settings={settings}
            mode={mode}
            translating={structureLoading}
            hasDocument={!!activeDoc && !!content}
            zoom={zoom}
            sidebarOpen={sidebarOpen}
            sidebarFloating={ui.sidebarFloating}
            onToggleSidebar={() => setSidebarOpen((prev) => !prev)}
            onZoomChange={handleZoomChange}
            onServiceChange={(service) => updateSettings({ service })}
            onTargetChange={(targetLang) => updateSettings({ targetLang })}
            onModeChange={handleModeChange}
          />
          <div
            ref={readerAreaRef}
            className={`reader-area${noScroll ? " no-scroll" : ""}`}
            onMouseUp={handleReaderMouseUp}
          >
            {!activeDoc && (
              <div className="empty-state">
                <div className="empty-state-title">ScholaRust</div>
                <div>
                  {ui.sidebarFloating
                    ? "移至窗口左侧边缘或按 Ctrl+B 展开文库，也可直接拖入文档开始阅读"
                    : "点击左侧「打开文件」或拖入文档，开始沉浸式对照阅读"}
                </div>
              </div>
            )}
            {activeDoc && contentLoading && <div className="reader-status">正在加载文档…</div>}
            {activeDoc && content && (
              <>
                {mode === "ocr" && (
                  <div className="ocr-hint">
                    在页面或图片上拖动框选区域，识别结果会显示在右侧「OCR」面板
                  </div>
                )}
                <div
                  ref={readerHostRef}
                  className={`${mode === "reading" ? "reader-hidden" : "reader-host"}${mode === "ocr" ? " ocr-mode" : ""}`}
                  onPointerDown={mode === "ocr" ? handleReaderPointerDown : undefined}
                >
                  <Reader
                    key={`${content.kind}:${content.path}`}
                    content={content}
                    docId={activeDoc.id}
                    zoom={zoom}
                    extractorRef={extractorRef}
                    structureRef={structureRef}
                    readingStructureRef={readingStructureRef}
                    outlineRef={outlineRef}
                    onError={showError}
                    onSelection={handleReaderSelection}
                  />
                </div>
                {mode === "reading" && (
                  <ReadingView
                    title={activeDoc.title}
                    structure={structure}
                    loading={structureLoading}
                    extractProgress={extractProgress}
                    translations={blockTranslations}
                    batchRunning={batchRunning}
                    fontSize={ui.readingFontSize}
                    onFontSizeChange={(readingFontSize) => updateSettings({ readingFontSize })}
                    showTranslation={ui.showTranslationByDefault}
                    onShowTranslationChange={(showTranslationByDefault) =>
                      updateSettings({ showTranslationByDefault })
                    }
                    lineHeight={ui.readingLineHeight}
                    maxWidth={ui.readingMaxWidth}
                    fontFamily={ui.readingFontFamily}
                    onTranslateBlock={translateBlock}
                    onTranslateContent={() => translateContent()}
                    onCancel={cancelReading}
                    onCancelBatch={cancelBatch}
                    hostRef={readingHostRef}
                  />
                )}
              </>
            )}
          </div>
        </main>
        <RightPane
          activePanelId={activePanelId}
          context={panelContext}
          onSelectPanel={handleSelectPanel}
          onClosePanel={handleClosePanel}
          panelWidth={paneWidth}
          getMaxPanelWidth={getMaxPanelWidth}
          onPanelWidthChange={handlePanelWidthChange}
        />
      </div>
    </div>
  );
}

export default function App() {
  return (
    <ConfirmProvider>
      <AppShell />
    </ConfirmProvider>
  );
}
