// @vitest-environment happy-dom
import { act, createElement, createRef } from "react";
import type { MutableRefObject } from "react";
import { createRoot } from "react-dom/client";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import SettingsPanel from "./SettingsPanel";
import { ConfirmProvider } from "../components/ConfirmProvider";
import type { PanelContext } from "./registry";
import * as api from "../api";
import type { Settings } from "../types";

vi.mock("../api", () => ({
  modelStatus: vi.fn(),
  startModel: vi.fn(),
  stopModel: vi.fn(),
  ocrModelInfo: vi.fn(),
  ocrStatus: vi.fn(),
  startOcr: vi.fn(),
  stopOcr: vi.fn(),
}));

let root: Root;
let host: HTMLDivElement;

const baseSettings: Settings = {
  targetLang: "zh-CN",
  service: "google",
  openaiEndpoint: "https://api.openai.com/v1",
  openaiModel: "gpt-4o-mini",
  openaiKey: "",
  theme: "system",
  sidebarFloating: false,
  sidebarAutoClose: true,
  sidebarWidth: 240,
  defaultViewMode: "original",
  readingFontSize: 17,
  readingLineHeight: 1.85,
  readingMaxWidth: "standard",
  readingFontFamily: "sans",
  showTranslationByDefault: true,
  autoTranslateSelection: true,
  autoOpenTranslatePanel: true,
  batchConcurrency: 3,
};

function makeContext(overrides: Partial<PanelContext> = {}): PanelContext {
  const mutable = <T,>(): MutableRefObject<T | null> => ({ current: null });
  return {
    document: null,
    content: null,
    mode: "original",
    structure: null,
    extractorRef: mutable(),
    structureRef: mutable(),
    outlineRef: mutable(),
    readerHostRef: createRef<HTMLDivElement>(),
    readingHostRef: createRef<HTMLDivElement>(),
    selection: null,
    selectionText: null,
    ocr: null,
    services: [
      { id: "google", name: "Google" },
      { id: "openai", name: "OpenAI 兼容" },
    ],
    settings: baseSettings,
    plugins: [],
    onUpdateSettings: vi.fn(),
    onSaveSettings: vi.fn(async () => true),
    onTranslateSelection: vi.fn(),
    onRefreshPlugins: vi.fn(async () => {}),
    onShowOriginal: vi.fn(),
    onJumpToBlock: vi.fn(),
    onNotify: vi.fn(),
    ...overrides,
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.mocked(api.modelStatus).mockResolvedValue({ running: false, detail: "已停止" });
  vi.mocked(api.ocrModelInfo).mockResolvedValue({
    available: true,
    model: "MiniCPM-OCR.gguf",
    mmproj: "mmproj.gguf",
    dir: "models/ocr",
  });
  vi.mocked(api.ocrStatus).mockResolvedValue({ running: false, detail: "已停止" });
  vi.mocked(api.startOcr).mockResolvedValue({ running: true, detail: "运行中" });
  vi.mocked(api.stopOcr).mockResolvedValue({ running: false, detail: "已停止" });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});

async function renderPanel(context: PanelContext) {
  await act(async () => {
    root.render(createElement(ConfirmProvider, null, createElement(SettingsPanel, context)));
    await Promise.resolve();
  });
  await act(async () => {
    await Promise.resolve();
  });
}

function findSwitchByLabel(labelText: string): HTMLInputElement | null {
  const label = Array.from(host.querySelectorAll<HTMLLabelElement>(".setting-row-info")).find(
    (el) => el.textContent?.includes(labelText),
  );
  if (!label) return null;
  const id = label.getAttribute("for");
  return id ? host.querySelector<HTMLInputElement>(`#${CSS.escape(id)}`) : null;
}

describe("SettingsPanel", () => {
  it("toggles floating sidebar mode and exposes auto-close when enabled", async () => {
    const onUpdateSettings = vi.fn();
    await renderPanel(makeContext({ onUpdateSettings }));

    const floatingSwitch = findSwitchByLabel("侧边栏悬浮模式");
    expect(floatingSwitch).not.toBeNull();
    expect(floatingSwitch!.checked).toBe(false);
    expect(findSwitchByLabel("选文档后自动收起")).toBeNull();

    await act(async () => {
      floatingSwitch!.click();
    });
    expect(onUpdateSettings).toHaveBeenCalledWith({ sidebarFloating: true });

    await renderPanel(
      makeContext({
        settings: { ...baseSettings, sidebarFloating: true },
        onUpdateSettings,
      }),
    );
    const autoCloseSwitch = findSwitchByLabel("选文档后自动收起");
    expect(autoCloseSwitch).not.toBeNull();
    expect(autoCloseSwitch!.checked).toBe(true);
    await act(async () => {
      autoCloseSwitch!.click();
    });
    expect(onUpdateSettings).toHaveBeenCalledWith({ sidebarAutoClose: false });
  });

  it("updates theme, reading typography, and selection translation settings immediately", async () => {
    const onUpdateSettings = vi.fn();
    await renderPanel(makeContext({ onUpdateSettings }));

    const clickOption = async (label: string) => {
      const btn = Array.from(host.querySelectorAll<HTMLButtonElement>(".segmented-control button")).find(
        (b) => b.textContent === label,
      );
      expect(btn).toBeDefined();
      await act(async () => btn!.click());
    };

    await clickOption("深色");
    expect(onUpdateSettings).toHaveBeenCalledWith({ theme: "dark" });

    await clickOption("衬线体");
    expect(onUpdateSettings).toHaveBeenCalledWith({ readingFontFamily: "serif" });

    await clickOption("宽栏");
    expect(onUpdateSettings).toHaveBeenCalledWith({ readingMaxWidth: "wide" });

    const autoTranslate = findSwitchByLabel("划词自动翻译");
    expect(autoTranslate).not.toBeNull();
    await act(async () => autoTranslate!.click());
    expect(onUpdateSettings).toHaveBeenCalledWith({ autoTranslateSelection: false });
  });

  it("toggles OpenAI API key visibility and saves credentials", async () => {
    const onSaveSettings = vi.fn(async () => true);
    await renderPanel(
      makeContext({
        settings: { ...baseSettings, service: "openai" },
        onSaveSettings,
      }),
    );

    const keyInput = host.querySelector<HTMLInputElement>(".password-input-wrap input")!;
    expect(keyInput.type).toBe("password");
    const toggleBtn = host.querySelector<HTMLButtonElement>(".password-toggle")!;
    await act(async () => toggleBtn.click());
    expect(keyInput.type).toBe("text");

    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(
        window.HTMLInputElement.prototype,
        "value",
      )?.set;
      setter?.call(keyInput, "sk-test-123");
      keyInput.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const saveBtn = Array.from(host.querySelectorAll<HTMLButtonElement>("button")).find((b) =>
      b.textContent?.includes("保存接口配置"),
    )!;
    await act(async () => {
      saveBtn.click();
      await Promise.resolve();
    });
    expect(onSaveSettings).toHaveBeenCalledWith(
      expect.objectContaining({ openaiKey: "sk-test-123" }),
    );
  });

  it("starts and stops the OCR model service from settings", async () => {
    await renderPanel(makeContext());
    const sections = Array.from(host.querySelectorAll("section.panel-section"));
    const ocrSection = sections.find((s) => s.textContent?.includes("OCR 模型"))!;
    const startBtn = Array.from(ocrSection.querySelectorAll<HTMLButtonElement>("button")).find(
      (b) => b.textContent?.includes("启动"),
    )!;
    expect(startBtn.disabled).toBe(false);
    await act(async () => {
      startBtn.click();
      await Promise.resolve();
    });
    expect(api.startOcr).toHaveBeenCalledTimes(1);
  });

  it("configures close behavior and cross-app selection translation options", async () => {
    const onUpdateSettings = vi.fn();
    await renderPanel(makeContext({ onUpdateSettings }));

    const trayBtn = Array.from(host.querySelectorAll<HTMLButtonElement>(".segmented-control button")).find(
      (b) => b.textContent === "最小化到托盘",
    )!;
    await act(async () => trayBtn.click());
    expect(onUpdateSettings).toHaveBeenCalledWith({ closeBehavior: "tray" });

    const crossSwitch = findSwitchByLabel("启用跨软件划词翻译");
    expect(crossSwitch).not.toBeNull();
    expect(findSwitchByLabel("仅最小化到托盘时生效")).toBeNull();
    await act(async () => crossSwitch!.click());
    expect(onUpdateSettings).toHaveBeenCalledWith({ crossAppTranslateEnabled: true });

    await renderPanel(
      makeContext({
        settings: { ...baseSettings, crossAppTranslateEnabled: true },
        onUpdateSettings,
      }),
    );

    const autoBtn = Array.from(host.querySelectorAll<HTMLButtonElement>(".segmented-control button")).find(
      (b) => b.textContent === "自动显示",
    )!;
    await act(async () => autoBtn.click());
    expect(onUpdateSettings).toHaveBeenCalledWith({ crossAppTranslateMode: "auto" });

    const onlyTray = findSwitchByLabel("仅最小化到托盘时生效");
    expect(onlyTray).not.toBeNull();
    await act(async () => onlyTray!.click());
    expect(onUpdateSettings).toHaveBeenCalledWith({ crossAppTranslateOnlyInTray: true });
  });
});
