// @vitest-environment happy-dom
import { act, createElement } from "react";
import type { ComponentProps } from "react";
import { createRoot } from "react-dom/client";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { open } from "@tauri-apps/plugin-dialog";
import type { DragDropEvent } from "@tauri-apps/api/webview";
import type { PhysicalPosition } from "@tauri-apps/api/dpi";
import ExtensionsPanel from "./ExtensionsPanel";
import * as api from "../api";
import type { PluginInfo, PluginPreview } from "../types";

const webview = vi.hoisted(() => ({ onDragDropEvent: vi.fn(), unlisten: vi.fn() }));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: webview.onDragDropEvent }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
vi.mock("../api", () => ({
  inspectPlugin: vi.fn(),
  importPlugin: vi.fn(),
  pluginReadme: vi.fn(),
  setPluginEnabled: vi.fn(),
  removePlugin: vi.fn(),
}));

const preview: PluginPreview = {
  info: {
    name: "解析插件",
    version: "1.1.0",
    description: "",
    enabled: true,
    apiVersion: 2,
    kind: "parser",
    permissions: { docRead: true, storage: true, http: ["api.example.com"] },
    contributes: {
      panels: [],
      parsers: [{ id: "custom", extensions: ["foo"] }],
    },
  },
  digest: "a".repeat(64),
  installed: null,
  versionChange: "new",
  conflicts: [],
};

let root: Root;
let host: HTMLDivElement;
let dragHandler: ((event: { payload: DragDropEvent }) => void) | null;

beforeEach(() => {
  vi.clearAllMocks();
  dragHandler = null;
  webview.onDragDropEvent.mockImplementation(async (handler) => {
    dragHandler = handler;
    return webview.unlisten;
  });
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});

async function render(plugins: PluginInfo[] = []) {
  const props = {
    plugins,
    onRefreshPlugins: vi.fn().mockResolvedValue(undefined),
  } as unknown as ComponentProps<typeof ExtensionsPanel>;
  await act(async () => {
    root.render(createElement(ExtensionsPanel, props));
  });
}

function button(label: string): HTMLButtonElement | undefined {
  return Array.from(host.querySelectorAll("button")).find((item) =>
    item.textContent?.includes(label),
  );
}

async function click(label: string) {
  await act(async () => {
    button(label)?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    await Promise.resolve();
  });
  await act(async () => { await Promise.resolve(); });
}

describe("plugin install consent", () => {
  it("previews permissions and digest before installing", async () => {
    vi.mocked(open).mockResolvedValue("C:/plugins/pkg.zip");
    vi.mocked(api.inspectPlugin).mockResolvedValue(preview);
    vi.mocked(api.importPlugin).mockResolvedValue(preview.info);
    await render();

    await click("导入插件包");
    expect(api.inspectPlugin).toHaveBeenCalledWith("C:/plugins/pkg.zip");
    expect(api.importPlugin).not.toHaveBeenCalled();
    expect(host.textContent).toContain("新增权限");
    expect(host.textContent).toContain("只读文档");
    expect(host.textContent).toContain("a".repeat(64));

    await click("确认安装");
    expect(api.importPlugin).toHaveBeenCalledWith("C:/plugins/pkg.zip");
  });

  it("blocks installation when an extension conflicts", async () => {
    vi.mocked(open).mockResolvedValue("C:/plugins/pkg.zip");
    vi.mocked(api.inspectPlugin).mockResolvedValue({
      ...preview,
      conflicts: [{ extension: "foo", plugin: "旧解析" }],
    });
    await render();

    await click("导入插件包");
    expect(host.textContent).toContain("无法安装");
    const confirm = button("确认安装");
    expect(confirm?.disabled).toBe(true);
    await click("确认安装");
    expect(api.importPlugin).not.toHaveBeenCalled();
  });
});

describe("compact plugin list", () => {
  it("shows a single summary row and expands it on activation", async () => {
    await render([{ ...preview.info, description: "解析自定义材料数据" }]);
    const summary = host.querySelector<HTMLButtonElement>(".extension-summary")!;
    expect(summary.textContent).toContain("解析插件");
    expect(summary.getAttribute("aria-expanded")).toBe("false");
    expect(host.querySelector(".extension-details")?.textContent).toContain("解析自定义材料数据");

    await act(async () => {
      summary.click();
    });
    expect(summary.getAttribute("aria-expanded")).toBe("true");
  });
});

describe("plugin drag and drop", () => {
  it("previews permissions for a zip dropped anywhere in the window", async () => {
    vi.mocked(api.inspectPlugin).mockResolvedValue(preview);
    await render();

    await act(async () => {
      dragHandler!({
        payload: {
          type: "enter",
          paths: ["C:/plugins/pkg.zip"],
          position: { x: 10, y: 10 } as PhysicalPosition,
        },
      });
    });
    expect(host.querySelector(".file-drop-overlay")).not.toBeNull();

    await act(async () => {
      dragHandler!({
        payload: {
          type: "drop",
          paths: ["C:/plugins/pkg.zip"],
          position: { x: 10, y: 10 } as PhysicalPosition,
        },
      });
      await Promise.resolve();
    });
    expect(api.inspectPlugin).toHaveBeenCalledWith("C:/plugins/pkg.zip");
    expect(api.importPlugin).not.toHaveBeenCalled();
    expect(host.querySelector(".plugin-detail")).not.toBeNull();
  });

  it("ignores document files handled by the app-level importer", async () => {
    await render();
    await act(async () => {
      dragHandler!({
        payload: {
          type: "drop",
          paths: ["C:/library/paper.pdf"],
          position: { x: 10, y: 10 } as PhysicalPosition,
        },
      });
      await Promise.resolve();
    });
    expect(api.inspectPlugin).not.toHaveBeenCalled();
    expect(host.querySelector(".extension-notice.error")).toBeNull();
  });

  it("leaves document DOM drops to the app-level importer", async () => {
    await render();
    const file = new File(["pdf"], "paper.pdf", { type: "application/pdf" });
    Object.defineProperty(file, "path", { value: "C:/library/paper.pdf" });
    const event = new Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(event, "dataTransfer", {
      value: { files: [file], types: ["Files"] },
    });

    await act(async () => {
      host.querySelector(".plugin-dropzone")!.dispatchEvent(event);
      await Promise.resolve();
    });
    expect(api.inspectPlugin).not.toHaveBeenCalled();
    expect(host.querySelector(".extension-notice.error")).toBeNull();
  });

  it("accepts a dropped zip through the DOM fallback", async () => {
    vi.mocked(api.inspectPlugin).mockResolvedValue(preview);
    await render();
    const file = new File(["zip"], "pkg.zip", { type: "application/zip" });
    Object.defineProperty(file, "path", { value: "C:/plugins/pkg.zip" });
    const event = new Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(event, "dataTransfer", {
      value: { files: [file], types: ["Files"] },
    });

    await act(async () => {
      host.querySelector(".plugin-dropzone")!.dispatchEvent(event);
      await Promise.resolve();
    });
    expect(api.inspectPlugin).toHaveBeenCalledWith("C:/plugins/pkg.zip");
  });
});
