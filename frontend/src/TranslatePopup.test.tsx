// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import TranslatePopup from "./TranslatePopup";
import * as api from "./api";
import type { PopupPayload } from "./types";

const eventListeners = vi.hoisted(() => new Map<string, (event: { payload: unknown }) => void>());

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    eventListeners.set(name, handler);
    return () => {
      if (eventListeners.get(name) === handler) eventListeners.delete(name);
    };
  }),
}));

vi.mock("./api", () => ({
  getSettings: vi.fn(),
  listServices: vi.fn(),
  getPopupPayload: vi.fn(),
  translateText: vi.fn(),
  expandTranslatePopup: vi.fn(async () => {}),
  hideTranslatePopup: vi.fn(async () => {}),
  setPopupPinned: vi.fn(async (pinned: boolean) => pinned),
  setPopupIconHovered: vi.fn(async () => {}),
  popupStartDragging: vi.fn(async () => {}),
  openMainFromPopup: vi.fn(async () => {}),
  setSettings: vi.fn(async () => {}),
}));

let root: Root;
let host: HTMLDivElement;

async function renderPopup(payload: PopupPayload) {
  vi.mocked(api.getPopupPayload).mockResolvedValue(payload);
  await act(async () => {
    root.render(createElement(TranslatePopup));
    await Promise.resolve();
  });
  await act(async () => {
    await Promise.resolve();
  });
}

beforeEach(() => {
  vi.clearAllMocks();
  eventListeners.clear();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.mocked(api.getSettings).mockResolvedValue({
    service: "google",
    targetLang: "zh-CN",
    openaiEndpoint: "",
    openaiModel: "",
    openaiKey: "",
  });
  vi.mocked(api.listServices).mockResolvedValue([{ id: "google", name: "Google" }]);
  vi.mocked(api.translateText).mockResolvedValue({ raw: "hello", result: "你好" });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});

describe("TranslatePopup", () => {
  it("renders floating badge in icon phase and expands on click", async () => {
    await renderPopup({ seq: 1, phase: "icon", text: "hello", pinned: false });
    const badge = host.querySelector<HTMLButtonElement>(".popup-badge-btn");
    expect(badge).not.toBeNull();
    expect(api.translateText).not.toHaveBeenCalled();

    await act(async () => {
      badge!.click();
    });
    expect(api.expandTranslatePopup).toHaveBeenCalledTimes(1);
  });

  it("translates text in card phase, supports pin, copy, and Escape close", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });

    await renderPopup({ seq: 2, phase: "card", text: "hello", pinned: false });
    expect(api.translateText).toHaveBeenCalledWith("hello", "google", "zh-CN");
    expect(host.querySelector(".popup-translated")?.textContent).toBe("你好");

    const pinBtn = host.querySelector<HTMLButtonElement>('[aria-label="固定"]')!;
    await act(async () => {
      pinBtn.click();
      await Promise.resolve();
    });
    expect(api.setPopupPinned).toHaveBeenCalledWith(true);

    const copyBtn = Array.from(host.querySelectorAll<HTMLButtonElement>("button")).find((b) =>
      b.textContent?.includes("复制译文"),
    )!;
    await act(async () => {
      copyBtn.click();
      await Promise.resolve();
    });
    expect(writeText).toHaveBeenCalledWith("你好");

    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(api.hideTranslatePopup).toHaveBeenCalledTimes(1);
  });

  it("shows empty notice without invoking translation", async () => {
    await renderPopup({
      seq: 3,
      phase: "card",
      text: "",
      pinned: false,
      emptyNotice: "剪贴板中暂无可翻译的文字",
    });
    expect(host.querySelector(".popup-empty")?.textContent).toContain("剪贴板中暂无可翻译的文字");
    expect(api.translateText).not.toHaveBeenCalled();
  });
});
