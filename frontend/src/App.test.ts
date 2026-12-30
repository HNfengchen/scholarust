// @vitest-environment happy-dom
import { act, createElement, StrictMode, useEffect } from "react";
import type { ComponentProps } from "react";
import { createRoot } from "react-dom/client";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import * as api from "./api";
import type { DragDropEvent } from "@tauri-apps/api/webview";
import type { PhysicalPosition } from "@tauri-apps/api/dpi";
import type Sidebar from "./components/Sidebar";
import type Toolbar from "./components/Toolbar";
import type ReadingView from "./components/ReadingView";
import type Reader from "./components/Reader";
import type { DocumentInfo, TranslationResult } from "./types";
import type { DocumentStructure } from "./structure";

let sidebar: ComponentProps<typeof Sidebar>;
let toolbar: ComponentProps<typeof Toolbar>;
let reading: ComponentProps<typeof ReadingView>;
let dragHandler: ((event: { payload: DragDropEvent }) => void) | null;
const extract = vi.fn<(docId: string) => Promise<DocumentStructure>>();
const webview = vi.hoisted(() => ({ onDragDropEvent: vi.fn(), unlisten: vi.fn() }));
const eventListeners = vi.hoisted(() => new Map<string, (event: { payload: unknown }) => void>());

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: webview.onDragDropEvent }),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    eventListeners.set(name, handler);
    return () => {
      if (eventListeners.get(name) === handler) eventListeners.delete(name);
    };
  }),
}));

vi.mock("./components/Sidebar", () => ({
  default: (props: typeof sidebar) => { sidebar = props; return null; },
}));
vi.mock("./components/Toolbar", () => ({
  default: (props: typeof toolbar) => { toolbar = props; return null; },
}));
vi.mock("./components/ReadingView", () => ({
  default: (props: typeof reading) => { reading = props; return null; },
}));
vi.mock("./components/Reader", () => ({
  default: ({ docId, readingStructureRef }: ComponentProps<typeof Reader>) => {
    useEffect(() => {
      readingStructureRef.current = () => extract(docId);
      return () => { readingStructureRef.current = null; };
    }, [docId, readingStructureRef]);
    return null;
  },
}));
vi.mock("./components/RightPane", () => ({ default: () => null, MIN_PANEL_WIDTH: 240 }));
vi.mock("./panels", () => ({}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
vi.mock("./api", () => ({
  getLibrary: vi.fn(), listServices: vi.fn(), getSettings: vi.fn(), listPlugins: vi.fn(),
  getContent: vi.fn(), translateText: vi.fn(), removeDocument: vi.fn(), openDocument: vi.fn(),
  setSettings: vi.fn(async () => {}),
  deleteCollection: vi.fn(async () => {}),
  setPluginDocument: vi.fn(async () => {}),
  takePendingFiles: vi.fn(async () => []),
}));

const doc = (id: string): DocumentInfo => ({
  id, title: id, path: `${id}.epub`, kind: "epub", tags: [], collectionIds: [],
});
const a = doc("a");
const b = doc("b");
const structure = (docId: string): DocumentStructure => ({
  removedLines: 0,
  blocks: Array.from({ length: 5 }, (_, index) => ({
    id: docId === "a" ? index + 1 : index + 10,
    text: `${docId}-${index}`, kind: "paragraph", page: null, level: 0,
  })),
});
function deferred() {
  let resolve!: (value: TranslationResult) => void;
  let reject!: (reason: Error) => void;
  const promise = new Promise<TranslationResult>((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}
const result = { raw: "source", result: "translated" };
let root: Root;
let host: HTMLDivElement;

async function select(doc: DocumentInfo) {
  await act(async () => { sidebar.onSelect(doc); });
  await act(async () => { toolbar.onModeChange("reading"); });
}

beforeEach(async () => {
  vi.clearAllMocks();
  dragHandler = null;
  eventListeners.clear();
  webview.onDragDropEvent.mockImplementation(async (handler) => {
    dragHandler = handler;
    return webview.unlisten;
  });
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  window.localStorage.clear();
  vi.mocked(api.takePendingFiles).mockResolvedValue([]);
  vi.mocked(api.getLibrary).mockResolvedValue({ documents: [a, b], collections: [] });
  vi.mocked(api.listServices).mockResolvedValue([]);
  vi.mocked(api.listPlugins).mockResolvedValue([]);
  vi.mocked(api.getSettings).mockResolvedValue({
    service: "", targetLang: "zh-CN", openaiEndpoint: "", openaiModel: "", openaiKey: "",
  });
  vi.mocked(api.getContent).mockImplementation(async (id) => ({
    kind: "epub", path: `${id}.epub`, html: null, raw: null,
  }));
  vi.mocked(api.removeDocument).mockResolvedValue(undefined);
  extract.mockImplementation(async (id) => structure(id));
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  await act(async () => { root.render(createElement(StrictMode, null, createElement(App))); });
});

afterEach(async () => {
  await act(async () => { root.unmount(); });
  host.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("document-scoped translation cache", () => {
  it("settles success, API errors and rejections in the original book without mixing books", async () => {
    const requests = [deferred(), deferred(), deferred()];
    for (const request of requests) vi.mocked(api.translateText).mockImplementationOnce(() => request.promise);
    await select(a);
    await act(async () => {
      for (const block of reading.structure!.blocks.slice(0, 3)) reading.onTranslateBlock(block);
    });
    expect(Object.values(reading.translations).map((entry) => entry.status)).toEqual([
      "loading", "loading", "loading",
    ]);
    await select(b);
    vi.mocked(api.translateText).mockResolvedValueOnce(result);
    await act(async () => { reading.onTranslateBlock(reading.structure!.blocks[0]); });
    const bTranslations = reading.translations;
    await act(async () => {
      requests[0].resolve(result);
      requests[1].resolve({ ...result, error: "service error" });
      requests[2].reject(new Error("network error"));
    });
    expect(reading.translations).toEqual(bTranslations);
    await select(a);
    expect(reading.translations).toEqual({
      1: { status: "done", result },
      2: { status: "error", message: "service error", result: { ...result, error: "service error" } },
      3: { status: "error", message: "Error: network error" },
    });
    expect(extract.mock.calls.filter(([id]) => id === a.id)).toHaveLength(1);
    await select(b);
    expect(reading.translations).toEqual(bTranslations);
  });

  it.each(["switch", "cancel"])("keeps in-flight batch results but stops scheduling after %s", async (action) => {
    const request = deferred();
    vi.mocked(api.translateText).mockImplementation(() => request.promise);
    await select(a);
    let batch!: Promise<void>;
    await act(async () => { batch = reading.onTranslateContent(); });
    expect(api.translateText).toHaveBeenCalledTimes(3);
    expect(Object.keys(reading.translations)).toHaveLength(3);
    if (action === "switch") await select(b);
    else await act(async () => { reading.onCancelBatch(); });
    await act(async () => { request.resolve(result); await batch; });
    expect(api.translateText).toHaveBeenCalledTimes(3);
    if (action === "switch") await select(a);
    expect(reading.batchRunning).toBe(false);
    expect(reading.translations).toEqual({
      1: { status: "done", result }, 2: { status: "done", result }, 3: { status: "done", result },
    });
  });

  it.each(["active", "background"])("does not recreate a removed %s book's cache on late completion", async (location) => {
    const request = deferred();
    vi.mocked(api.translateText).mockImplementation(() => request.promise);
    await select(a);
    await act(async () => { reading.onTranslateBlock(reading.structure!.blocks[0]); });
    if (location === "background") await select(b);
    await act(async () => { sidebar.onRemove(a); });
    const remove = host.querySelector<HTMLButtonElement>(".confirm-actions .btn-danger");
    expect(remove).not.toBeNull();
    await act(async () => { remove!.click(); });
    expect(sidebar.activeId).toBe(location === "active" ? null : b.id);
    await act(async () => { request.resolve(result); });
    // Reopening the same ID must extract anew, not revive the deleted cache.
    await select(a);
    expect(extract.mock.calls.filter(([id]) => id === a.id)).toHaveLength(2);
    expect(reading.translations).toEqual({});
  });
});

describe("removal confirmation", () => {
  it("keeps the document when the confirmation is cancelled", async () => {
    await act(async () => { sidebar.onRemove(a); });
    const cancel = host.querySelector<HTMLButtonElement>(".confirm-actions .btn");
    expect(host.querySelector(".confirm-card")).not.toBeNull();
    await act(async () => { cancel!.click(); });
    expect(api.removeDocument).not.toHaveBeenCalled();
    expect(sidebar.documents.map((doc) => doc.id)).toEqual(["a", "b"]);
    expect(host.querySelector(".confirm-card")).toBeNull();
  });

  it("removes the document after confirmation", async () => {
    await act(async () => { sidebar.onRemove(a); });
    const remove = host.querySelector<HTMLButtonElement>(".confirm-actions .btn-danger");
    await act(async () => { remove!.click(); });
    expect(api.removeDocument).toHaveBeenCalledWith("a");
    expect(sidebar.documents.map((doc) => doc.id)).toEqual(["b"]);
  });

  it("cancels batch removal without touching documents", async () => {
    let outcome = Promise.resolve(false);
    await act(async () => { outcome = sidebar.onRemoveMany([a, b]); });
    const cancel = host.querySelector<HTMLButtonElement>(".confirm-actions .btn");
    expect(host.textContent).toContain("所选 2 个文档");
    await act(async () => {
      cancel!.click();
      expect(await outcome).toBe(false);
    });
    expect(api.removeDocument).not.toHaveBeenCalled();
    expect(sidebar.documents.map((doc) => doc.id)).toEqual(["a", "b"]);
  });

  it("removes every selected document after confirmation", async () => {
    let outcome = Promise.resolve(false);
    await act(async () => { outcome = sidebar.onRemoveMany([a, b]); });
    const remove = host.querySelector<HTMLButtonElement>(".confirm-actions .btn-danger");
    await act(async () => {
      remove!.click();
      expect(await outcome).toBe(true);
    });
    expect(vi.mocked(api.removeDocument).mock.calls.map(([id]) => id)).toEqual(["a", "b"]);
    expect(sidebar.documents).toEqual([]);
  });
});

describe("document drag and drop", () => {
  it("opens dropped documents and displays the last one", async () => {
    const c = doc("c");
    const d = doc("d");
    vi.mocked(api.openDocument).mockImplementation(async (path) =>
      path.toLowerCase().endsWith(".pdf") ? c : d,
    );

    await act(async () => {
      dragHandler!({
        payload: {
          type: "drop",
          paths: ["C:/library/c.pdf", "C:/library/d.epub"],
          position: { x: 20, y: 20 } as PhysicalPosition,
        },
      });
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(vi.mocked(api.openDocument).mock.calls.map(([path]) => path)).toEqual([
      "C:/library/c.pdf",
      "C:/library/d.epub",
    ]);
    expect(sidebar.documents.map((item) => item.id)).toEqual(["a", "b", "c", "d"]);
    expect(sidebar.activeId).toBe("d");
  });

  it("imports documents through the DOM fallback while ignoring plugin packages", async () => {
    const c = doc("c");
    vi.mocked(api.openDocument).mockResolvedValue(c);
    const documentFile = new File(["pdf"], "paper.pdf", { type: "application/pdf" });
    Object.defineProperty(documentFile, "path", { value: "C:/library/paper.pdf" });
    const pluginFile = new File(["zip"], "pkg.zip", { type: "application/zip" });
    Object.defineProperty(pluginFile, "path", { value: "C:/plugins/pkg.zip" });
    const enter = new Event("dragenter", { bubbles: true, cancelable: true });
    Object.defineProperty(enter, "dataTransfer", {
      value: { types: ["Files"], items: [{ kind: "file", getAsFile: () => pluginFile }] },
    });
    const drop = new Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(drop, "dataTransfer", {
      value: { files: [documentFile, pluginFile], types: ["Files"] },
    });

    await act(async () => {
      host.querySelector(".app")!.dispatchEvent(enter);
    });
    expect(host.querySelector(".file-drop-overlay")).toBeNull();

    await act(async () => {
      host.querySelector(".app")!.dispatchEvent(drop);
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(api.openDocument).toHaveBeenCalledTimes(1);
    expect(api.openDocument).toHaveBeenCalledWith("C:/library/paper.pdf");
    expect(sidebar.documents.map((item) => item.id)).toEqual(["a", "b", "c"]);
    expect(sidebar.activeId).toBe("c");
  });

  it("shows a drop hint for documents and ignores plugin packages", async () => {
    await act(async () => {
      dragHandler!({
        payload: {
          type: "enter",
          paths: ["C:/library/c.pdf"],
          position: { x: 20, y: 20 } as PhysicalPosition,
        },
      });
    });
    expect(host.querySelector(".file-drop-overlay")?.textContent).toContain("松开以打开文档");

    await act(async () => {
      dragHandler!({ payload: { type: "leave" } });
      dragHandler!({
        payload: {
          type: "drop",
          paths: ["C:/plugins/pkg.zip"],
          position: { x: 20, y: 20 } as PhysicalPosition,
        },
      });
      await Promise.resolve();
    });
    expect(host.querySelector(".file-drop-overlay")).toBeNull();
    expect(api.openDocument).not.toHaveBeenCalled();
  });
});

describe("sidebar floating, shortcuts and collection reparenting", () => {
  it("toggles floating sidebar setting and supports Ctrl+B shortcut", async () => {
    expect(sidebar.floating).toBe(false);
    expect(sidebar.open).toBe(true);

    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "b", ctrlKey: true, bubbles: true }));
    });
    expect(sidebar.open).toBe(false);

    await act(async () => {
      sidebar.onToggleFloating?.();
      await Promise.resolve();
    });
    expect(api.setSettings).toHaveBeenCalledWith(
      expect.objectContaining({ sidebarFloating: true }),
    );
    expect(sidebar.floating).toBe(true);
  });

  it("reparents child collections in UI state when deleting a parent collection", async () => {
    vi.mocked(api.getLibrary).mockResolvedValue({
      documents: [a],
      collections: [
        { id: "c1", name: "Parent", parentId: null },
        { id: "c2", name: "Child", parentId: "c1" },
      ],
    });
    await act(async () => {
      root.unmount();
      root = createRoot(host);
      root.render(createElement(StrictMode, null, createElement(App)));
    });
    expect(sidebar.collections).toHaveLength(2);
    await act(async () => {
      sidebar.onDeleteCollection("c1");
      await Promise.resolve();
    });
    expect(api.deleteCollection).toHaveBeenCalledWith("c1");
    expect(sidebar.collections).toEqual([{ id: "c2", name: "Child", parentId: null }]);
  });

  it("opens CLI pending files on startup and forwards warm open-files events", async () => {
    const cliDoc = doc("cli");
    const ipcDoc = doc("ipc");
    vi.mocked(api.openDocument).mockImplementation(async (path) =>
      path.includes("cli") ? cliDoc : ipcDoc,
    );
    vi.mocked(api.takePendingFiles)
      .mockResolvedValueOnce(["C:/docs/cli.pdf"])
      .mockResolvedValue([]);

    await act(async () => {
      root.unmount();
      root = createRoot(host);
      root.render(createElement(StrictMode, null, createElement(App)));
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(api.openDocument).toHaveBeenCalledWith("C:/docs/cli.pdf");
    expect(sidebar.activeId).toBe("cli");

    vi.mocked(api.takePendingFiles).mockResolvedValueOnce(["C:/docs/ipc.epub"]);
    await act(async () => {
      eventListeners.get("open-files")?.({ payload: undefined });
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(api.openDocument).toHaveBeenCalledWith("C:/docs/ipc.epub");
    expect(sidebar.activeId).toBe("ipc");
  });
});
