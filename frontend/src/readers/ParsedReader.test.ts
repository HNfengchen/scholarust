// @vitest-environment happy-dom
import { act, createElement } from "react";
import type { ComponentProps } from "react";
import { createRoot } from "react-dom/client";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import ParsedReader from "./ParsedReader";
import * as api from "../api";

vi.mock("../api", () => ({ parseDocument: vi.fn() }));

let root: Root;
let host: HTMLDivElement;
let props: ComponentProps<typeof ParsedReader>;

beforeEach(() => {
  vi.clearAllMocks();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  props = {
    docId: "custom-1",
    zoom: 1,
    extractorRef: { current: null },
    structureRef: { current: null },
    readingStructureRef: { current: null },
    outlineRef: { current: null },
    onError: vi.fn(),
  };
  vi.mocked(api.parseDocument).mockResolvedValue({
    title: "Custom",
    notice: "parsed by plugin",
    blocks: [
      { id: 0, kind: "heading", text: "Chapter", level: 1 },
      { id: 1, kind: "paragraph", text: "Body text", level: 0 },
    ],
  });
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});

async function render() {
  await act(async () => {
    root.render(createElement(ParsedReader, props));
    await Promise.resolve();
  });
  await act(async () => { await Promise.resolve(); });
}

describe("plugin parser reader", () => {
  it("shows extracted text and exposes structure, outline and paragraphs", async () => {
    await render();
    expect(host.textContent).toContain("Chapter");
    expect(host.textContent).toContain("Body text");

    const structure = await props.readingStructureRef.current!();
    expect(structure.blocks.map(({ kind, text }) => [kind, text])).toEqual([
      ["heading", "Chapter"],
      ["paragraph", "Body text"],
    ]);
    expect(structure.notice).toBe("parsed by plugin");

    const outline = await props.outlineRef.current!();
    expect(outline).toEqual([{ id: "plugin-0", text: "Chapter", level: 1 }]);
    const paragraphs = await props.extractorRef.current!();
    expect(paragraphs.map((paragraph) => paragraph.text)).toEqual(["Chapter", "Body text"]);
  });

  it("honours an aborted signal without calling the parser twice", async () => {
    await render();
    const controller = new AbortController();
    controller.abort();
    await expect(props.readingStructureRef.current!(undefined, controller.signal)).rejects.toMatchObject({
      name: "AbortError",
    });
    expect(api.parseDocument).toHaveBeenCalledTimes(1);
  });

  it("maps figure images into the reading structure", async () => {
    vi.mocked(api.parseDocument).mockResolvedValue({
      title: "Comic",
      notice: null,
      blocks: [
        {
          id: 0,
          kind: "figure",
          text: "图 1",
          level: 0,
          image: "data:image/png;base64,AA==",
        },
      ],
    });
    await render();
    const structure = await props.readingStructureRef.current!();
    expect(structure.blocks[0]).toMatchObject({
      kind: "figure",
      image: "data:image/png;base64,AA==",
      caption: "图 1",
    });
  });

  it("previews figure images in the original view", async () => {
    vi.mocked(api.parseDocument).mockResolvedValue({
      title: "photo",
      notice: null,
      blocks: [
        {
          id: 0,
          kind: "figure",
          text: "photo.png",
          level: 0,
          image: "data:image/png;base64,AA==",
        },
      ],
    });
    await render();
    expect(host.querySelector(".parsed-figure img")?.getAttribute("src")).toBe(
      "data:image/png;base64,AA==",
    );
    expect(host.querySelector("figcaption")?.textContent).toBe("photo.png");
    // Figure captions are rendered by the figure itself, not as loose text.
    expect(host.querySelector("pre")?.textContent ?? "").not.toContain("photo.png");
  });

  it("reports parser failures", async () => {
    vi.mocked(api.parseDocument).mockRejectedValue(new Error("bad format"));
    await render();
    expect(props.onError).toHaveBeenCalledWith(expect.stringContaining("bad format"));
    expect(host.textContent).toContain("插件解析失败");
  });

  it("renders structured lines with per-line hanging indent instead of a raw pre", async () => {
    vi.mocked(api.parseDocument).mockResolvedValue({
      title: "data",
      notice: null,
      blocks: [
        { id: 0, kind: "line", text: "{", level: 0, indent: 0 },
        { id: 1, kind: "line", text: "\"a\": [", level: 0, indent: 2 },
        { id: 2, kind: "line", text: "\"very long value\"", level: 0, indent: 4 },
      ],
    });
    await render();
    const lines = host.querySelectorAll(".parsed-line");
    expect(lines).toHaveLength(3);
    expect((lines[2] as HTMLDivElement).style.paddingLeft).toBe("4ch");
    expect(lines[2].textContent).toBe("\"very long value\"");
    expect(host.querySelector("pre")).toBeNull();
    const structure = await props.readingStructureRef.current!();
    expect(structure.blocks[2].indent).toBe(4);
  });

  it("keeps the raw pre for non-line plugin blocks", async () => {
    await render();
    expect(host.querySelector("pre.parsed-text")?.textContent).toContain("Body text");
    expect(host.querySelectorAll(".parsed-line")).toHaveLength(0);
  });

  it("colours matching bracket pairs alike and keys by level, without a legend", async () => {
    vi.mocked(api.parseDocument).mockResolvedValue({
      title: "data",
      notice: null,
      blocks: [
        { id: 0, kind: "line", text: "{", level: 0, indent: 0, spans: [{ text: "{", kind: "bracket", depth: 0 }] },
        {
          id: 1, kind: "line", text: "\"a\": [", level: 0, indent: 2,
          spans: [
            { text: "\"a\"", kind: "key", depth: 1 },
            { text: ": ", kind: "punct", depth: 1 },
            { text: "[", kind: "bracket", depth: 1 },
          ],
        },
        { id: 2, kind: "line", text: "1", level: 0, indent: 4, spans: [{ text: "1", kind: "number", depth: 2 }] },
        { id: 3, kind: "line", text: "]", level: 0, indent: 2, spans: [{ text: "]", kind: "bracket", depth: 1 }] },
        { id: 4, kind: "line", text: "}", level: 0, indent: 0, spans: [{ text: "}", kind: "bracket", depth: 0 }] },
      ],
    });
    await render();
    const color = (el: Element | null | undefined) => (el as HTMLElement | null)?.style.color ?? "";
    const lines = host.querySelectorAll(".parsed-line");
    expect(lines).toHaveLength(5);
    expect(lines[1].textContent).toBe("\"a\": [");
    expect(color(lines[1].lastElementChild)).toBe(color(lines[3].firstElementChild));
    expect(color(lines[0].firstElementChild)).toBe(color(lines[4].firstElementChild));
    expect(color(lines[1].firstElementChild)).toBe(color(lines[1].lastElementChild));
    expect(color(lines[0].firstElementChild)).not.toBe(color(lines[1].firstElementChild));
    expect(color(lines[2].firstElementChild)).not.toBe(color(lines[0].firstElementChild));
    expect((lines[1].firstElementChild as HTMLElement).style.fontWeight).toBe("600");
    expect(host.querySelector(".syntax-legend")).toBeNull();
    const structure = await props.readingStructureRef.current!();
    expect(structure.blocks[1].spans?.[0].kind).toBe("key");
    expect(structure.blocks[2].spans?.[0].depth).toBe(2);
  });
});
