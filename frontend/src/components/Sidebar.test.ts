// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import Sidebar, { clampPopoverPosition } from "./Sidebar";
import { ConfirmProvider } from "./ConfirmProvider";
import type { DocumentInfo, PluginFormatFilter } from "../types";

const imageDoc: DocumentInfo = {
  id: "img-1",
  path: "a.png",
  title: "示意图",
  kind: "plugin:png",
  tags: [],
  collectionIds: [],
};
const markdownDoc: DocumentInfo = {
  id: "md-1",
  path: "a.md",
  title: "文稿",
  kind: "markdown",
  tags: [],
  collectionIds: [],
};
const imageFormats: PluginFormatFilter[] = [
  { key: "plugin-format:图片导入:image", label: "图片", extensions: ["png", "jpg"] },
];

let root: Root;
let host: HTMLDivElement;
const onRemoveMany = vi.fn<(docs: DocumentInfo[]) => Promise<boolean>>();

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  onRemoveMany.mockReset();
  onRemoveMany.mockResolvedValue(true);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});

async function render(documents: DocumentInfo[], pluginFormats: PluginFormatFilter[]) {
  await act(async () => {
    root.render(
      createElement(Sidebar, {
        documents,
        collections: [],
        pluginFormats,
        activeId: null,
        recentIds: [],
        opening: false,
        onOpenFiles: vi.fn(),
        onSelect: vi.fn(),
        onRemove: vi.fn(),
        onRemoveMany,
        onCreateCollection: vi.fn(),
        onRenameCollection: vi.fn(),
        onDeleteCollection: vi.fn(),
        onUpdateDocMeta: vi.fn(),
      }),
    );
  });
}

const formatOptions = () =>
  Array.from(host.querySelectorAll<HTMLOptionElement>(".kind-filter option")).map(
    (option) => option.textContent,
  );

async function clickButton(label: string) {
  const target = Array.from(host.querySelectorAll<HTMLButtonElement>("button")).find((item) =>
    item.textContent?.includes(label),
  );
  expect(target).toBeDefined();
  await act(async () => {
    target!.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("sidebar format filter", () => {
  it("adds a format entry contributed by an enabled parser plugin", async () => {
    await render([imageDoc, markdownDoc], imageFormats);
    expect(formatOptions()).toContain("图片（1）");
  });

  it("filters plugin documents when that format is selected", async () => {
    await render([imageDoc, markdownDoc], imageFormats);
    const select = host.querySelector<HTMLSelectElement>(".kind-filter select")!;
    await act(async () => {
      select.value = imageFormats[0].key;
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(host.querySelector(".doc-list-header")?.textContent).toContain("图片 · 1");
    expect(host.textContent).toContain("示意图");
    expect(host.textContent).not.toContain("文稿");
  });

  it("does not invent the image format when no plugin provides it", async () => {
    await render([imageDoc], []);
    expect(formatOptions().some((label) => label?.startsWith("图片"))).toBe(false);
  });
});

describe("batch removal", () => {
  it("selects rows and removes them through the batch action", async () => {
    await render([imageDoc, markdownDoc], imageFormats);
    await clickButton("批量处理");
    expect(host.querySelectorAll(".doc-check")).toHaveLength(2);
    const selectAll = host.querySelector<HTMLInputElement>(".batch-bar input[type=checkbox]")!;
    await act(async () => {
      selectAll.click();
    });
    expect(host.textContent).toContain("已选 2");
    await clickButton("移除所选");
    expect(onRemoveMany).toHaveBeenCalledTimes(1);
    expect(onRemoveMany.mock.calls[0][0].map((doc) => doc.id)).toEqual(["img-1", "md-1"]);
    expect(host.querySelectorAll(".doc-check")).toHaveLength(0);
  });

  it("keeps the selection when the batch removal is declined", async () => {
    onRemoveMany.mockResolvedValue(false);
    await render([imageDoc, markdownDoc], imageFormats);
    await clickButton("批量处理");
    const rows = host.querySelectorAll<HTMLElement>(".doc-item");
    await act(async () => {
      rows[0].click();
    });
    expect(host.textContent).toContain("已选 1");
    await clickButton("移除所选");
    expect(host.textContent).toContain("已选 1");
    expect(host.querySelectorAll(".doc-check")).toHaveLength(2);
  });

  it("drops selected ids that no longer exist", async () => {
    await render([imageDoc, markdownDoc], imageFormats);
    await clickButton("批量处理");
    const rows = host.querySelectorAll<HTMLElement>(".doc-item");
    await act(async () => {
      rows[0].click();
    });
    expect(host.textContent).toContain("已选 1");
    await render([markdownDoc], imageFormats);
    expect(host.textContent).toContain("已选 0");
    expect(host.querySelectorAll(".doc-check")).toHaveLength(1);
  });
});

describe("popover placement", () => {
  it("flips above the anchor when there is no room below", () => {
    expect(
      clampPopoverPosition(
        { left: 100, top: 850, bottom: 870 },
        { width: 168, height: 120 },
        { width: 1024, height: 900 },
      ),
    ).toEqual({ left: 100, top: 728 });
  });

  it("keeps the menu inside the window edges", () => {
    expect(
      clampPopoverPosition(
        { left: 1000, top: 100, bottom: 120 },
        { width: 168, height: 200 },
        { width: 1024, height: 900 },
      ),
    ).toEqual({ left: 1024 - 168 - 8, top: 122 });
  });
});

describe("floating sidebar and library filter", () => {
  it("shows left-edge trigger when floating and closed, and auto-closes on document select", async () => {
    const onOpenChange = vi.fn();
    const onSelect = vi.fn();
    await act(async () => {
      root.render(
        createElement(Sidebar, {
          documents: [imageDoc, markdownDoc],
          collections: [],
          pluginFormats: imageFormats,
          activeId: null,
          recentIds: [],
          opening: false,
          floating: true,
          open: false,
          autoCloseOnSelect: true,
          onOpenChange,
          onOpenFiles: vi.fn(),
          onSelect,
          onRemove: vi.fn(),
          onRemoveMany,
          onCreateCollection: vi.fn(),
          onRenameCollection: vi.fn(),
          onDeleteCollection: vi.fn(),
          onUpdateDocMeta: vi.fn(),
        }),
      );
    });
    const edgeTab = host.querySelector<HTMLButtonElement>(".sidebar-edge-tab");
    expect(edgeTab).not.toBeNull();
    await act(async () => edgeTab!.click());
    expect(onOpenChange).toHaveBeenCalledWith(true);

    onOpenChange.mockReset();
    await act(async () => {
      root.render(
        createElement(Sidebar, {
          documents: [imageDoc, markdownDoc],
          collections: [],
          pluginFormats: imageFormats,
          activeId: null,
          recentIds: [],
          opening: false,
          floating: true,
          open: true,
          autoCloseOnSelect: true,
          onOpenChange,
          onOpenFiles: vi.fn(),
          onSelect,
          onRemove: vi.fn(),
          onRemoveMany,
          onCreateCollection: vi.fn(),
          onRenameCollection: vi.fn(),
          onDeleteCollection: vi.fn(),
          onUpdateDocMeta: vi.fn(),
        }),
      );
    });
    const firstDoc = host.querySelector<HTMLElement>(".doc-item")!;
    await act(async () => firstDoc.click());
    expect(onSelect).toHaveBeenCalledWith(imageDoc);
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("filters documents by title and creates collections with the in-app prompt dialog", async () => {
    const onCreateCollection = vi.fn();
    await act(async () => {
      root.render(
        createElement(
          ConfirmProvider,
          null,
          createElement(Sidebar, {
            documents: [imageDoc, markdownDoc],
            collections: [],
            pluginFormats: imageFormats,
            activeId: null,
            recentIds: [],
            opening: false,
            onOpenFiles: vi.fn(),
            onSelect: vi.fn(),
            onRemove: vi.fn(),
            onRemoveMany,
            onCreateCollection,
            onRenameCollection: vi.fn(),
            onDeleteCollection: vi.fn(),
            onUpdateDocMeta: vi.fn(),
          }),
        ),
      );
    });

    const filter = host.querySelector<HTMLInputElement>(".sidebar-filter-input")!;
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(
        window.HTMLInputElement.prototype,
        "value",
      )?.set;
      setter?.call(filter, "文稿");
      filter.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(host.querySelectorAll(".doc-item")).toHaveLength(1);
    expect(host.textContent).toContain("文稿");
    expect(host.textContent).not.toContain("示意图");

    const addBtn = host.querySelector<HTMLButtonElement>(".tree-add-btn")!;
    await act(async () => addBtn.click());
    const promptInput = host.querySelector<HTMLInputElement>(".prompt-input")!;
    expect(promptInput).not.toBeNull();
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(
        window.HTMLInputElement.prototype,
        "value",
      )?.set;
      setter?.call(promptInput, "精读论文");
      promptInput.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      host.querySelector<HTMLFormElement>(".prompt-card")!.dispatchEvent(
        new Event("submit", { bubbles: true, cancelable: true }),
      );
    });
    expect(onCreateCollection).toHaveBeenCalledWith("精读论文", null);
  });
});