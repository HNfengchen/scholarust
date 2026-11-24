// @vitest-environment happy-dom
import { act, createElement, createRef } from "react";
import type { MutableRefObject } from "react";
import { createRoot } from "react-dom/client";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import TranslatePanel from "./TranslatePanel";
import { pluginPanelDescriptors } from "./pluginPanels";
import type { PanelContext } from "./registry";
import * as api from "../api";
import type { PluginInfo, Settings } from "../types";

vi.mock("../api", () => ({
  pluginPanelAction: vi.fn(),
  pluginPanelContent: vi.fn(),
  modelStatus: vi.fn(),
  startModel: vi.fn(),
  stopModel: vi.fn(),
}));

let root: Root;
let host: HTMLDivElement;

beforeEach(() => {
  vi.clearAllMocks();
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

const settings: Settings = {
  targetLang: "zh-CN",
  service: "google",
  openaiEndpoint: "",
  openaiModel: "",
  openaiKey: "",
};

const textPlugin = (enabled = true): PluginInfo => ({
  name: "文本翻译",
  version: "0.1.0",
  description: "",
  enabled,
  apiVersion: 4,
  kind: "panel",
  permissions: { docRead: false, storage: false, http: [] },
  contributes: {
    panels: [
      {
        id: "text-translate",
        title: "文本翻译",
        attachTo: "translate",
        sections: [
          {
            type: "form",
            id: "translate",
            behavior: "translate",
            submitLabel: "翻译",
            fields: [{ id: "text", label: "原文", kind: "textarea", required: true }],
          },
        ],
      },
    ],
    parsers: [],
  },
});

function context(plugins: PluginInfo[]): PanelContext {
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
    services: [{ id: "google", name: "Google" }],
    settings,
    plugins,
    onUpdateSettings: vi.fn(),
    onSaveSettings: vi.fn(),
    onTranslateSelection: vi.fn(),
    onRefreshPlugins: vi.fn(),
    onShowOriginal: vi.fn(),
    onJumpToBlock: vi.fn(),
    onNotify: vi.fn(),
  };
}

async function render(plugins: PluginInfo[]) {
  await act(async () => {
    root.render(createElement(TranslatePanel, context(plugins)));
    await Promise.resolve();
  });
}

const button = (label: string) =>
  Array.from(host.querySelectorAll("button")).find((b) => b.textContent === label);

describe("translate panel plugin tabs", () => {
  it("keeps the plain layout when no plugin attaches", async () => {
    await render([]);
    expect(button("划词翻译")).toBeUndefined();
    expect(host.querySelector("h3")?.textContent).toBe("划词翻译");
  });

  it("ignores disabled plugins", async () => {
    await render([textPlugin(false)]);
    expect(button("文本翻译")).toBeUndefined();
  });

  it("mounts the attached tab and submits the translate form to the host", async () => {
    vi.mocked(api.pluginPanelAction).mockResolvedValue({
      sections: [{ type: "paragraph", text: "译文：你好" }],
    });
    await render([textPlugin()]);
    expect(button("划词翻译")).toBeDefined();
    await act(async () => {
      button("文本翻译")?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
      await Promise.resolve();
    });
    const textarea = host.querySelector("textarea");
    expect(textarea).not.toBeNull();
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(
        window.HTMLTextAreaElement.prototype,
        "value",
      )?.set;
      setter?.call(textarea, "hello");
      textarea?.dispatchEvent(new Event("input", { bubbles: true }));
      await Promise.resolve();
    });
    await act(async () => {
      host.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
    await act(async () => { await Promise.resolve(); });
    expect(api.pluginPanelAction).toHaveBeenCalledWith("文本翻译", "text-translate", "translate", {
      text: "hello",
    });
    expect(host.textContent).toContain("译文：你好");
  });

  it("excludes attached panels from standalone panel descriptors", () => {
    expect(pluginPanelDescriptors([textPlugin()])).toHaveLength(0);
    const standalone = textPlugin();
    standalone.contributes.panels[0].attachTo = undefined;
    expect(pluginPanelDescriptors([standalone])).toHaveLength(1);
  });
});