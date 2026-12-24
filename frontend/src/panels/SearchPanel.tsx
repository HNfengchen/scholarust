import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { PanelContext } from "./registry";
import {
  collectBlocks,
  clearHighlights,
  flashElement,
  highlightMatches,
  scrollToBlock,
} from "./readerDom";

interface SearchItem {
  index: number;
  text: string;
  page: number | null;
  blockId: number | null;
  element: HTMLElement | null;
}

const sleep = (ms: number) => new Promise((resolve) => window.setTimeout(resolve, ms));

function splitSnippet(
  text: string,
  needle: string,
): { before: string; match: string; after: string } {
  const pos = text.toLowerCase().indexOf(needle);
  if (pos < 0) return { before: text.slice(0, 80), match: "", after: "" };
  const start = Math.max(0, pos - 36);
  const end = Math.min(text.length, pos + needle.length + 44);
  const prefix = start > 0 ? "…" : "";
  const suffix = end < text.length ? "…" : "";
  return {
    before: `${prefix}${text.slice(start, pos)}`,
    match: text.slice(pos, pos + needle.length),
    after: `${text.slice(pos + needle.length, end)}${suffix}`,
  };
}

export default function SearchPanel({
  document,
  content,
  mode,
  structure,
  blockTranslations,
  extractorRef,
  readerHostRef,
  readingHostRef,
  searchFocusSeq,
  onShowOriginal,
}: PanelContext) {
  const [items, setItems] = useState<SearchItem[]>([]);
  const [query, setQuery] = useState("");
  const [activeResult, setActiveResult] = useState(-1);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (document) {
      inputRef.current?.focus();
      inputRef.current?.select();
    }
  }, [searchFocusSeq, document]);

  useEffect(() => {
    if (!document || !content) {
      setItems([]);
      return;
    }
    if (mode === "reading" && structure) {
      setItems(
        structure.blocks
          .map((block, index) => {
            const translated =
              blockTranslations?.[block.id]?.status === "done"
                ? blockTranslations[block.id]?.result?.result ?? ""
                : "";
            const combined = translated ? `${block.text}\n${translated}` : block.text;
            return {
              index,
              text: combined.trim(),
              page: block.page,
              blockId: block.id,
              element: null,
            };
          })
          .filter((item) => item.text.length > 0),
      );
      return;
    }

    let cancelled = false;
    const run = async () => {
      if (content.kind === "pdf") {
        let extract = extractorRef.current;
        let tries = 0;
        while (!extract && tries++ < 20 && !cancelled) {
          await sleep(300);
          extract = extractorRef.current;
        }
        if (cancelled || !extract) return;
        try {
          const paragraphs = await extract();
          if (cancelled) return;
          setItems(
            paragraphs.map((paragraph, index) => ({
              index,
              text: paragraph.text,
              page: paragraph.page,
              blockId: null,
              element: null,
            })),
          );
        } catch {
          /* ignore */
        }
      } else {
        let found = collectBlocks(readerHostRef.current);
        let tries = 0;
        while (found.length === 0 && tries++ < 12 && !cancelled) {
          await sleep(400);
          found = collectBlocks(readerHostRef.current);
        }
        if (cancelled) return;
        setItems(
          found.map((block, index) => ({
            index,
            text: block.text,
            page: null,
            blockId: null,
            element: block.element,
          })),
        );
      }
    };
    void run();
    return () => {
      cancelled = true;
    };
  }, [document, content, mode, structure, blockTranslations, extractorRef, readerHostRef]);

  const needle = query.trim().toLowerCase();
  const results = useMemo(
    () => (needle ? items.filter((item) => item.text.toLowerCase().includes(needle)) : []),
    [items, needle],
  );

  useEffect(() => {
    setActiveResult(-1);
    if (!needle) {
      clearHighlights(readerHostRef.current);
      clearHighlights(readingHostRef.current);
    }
  }, [needle, readerHostRef, readingHostRef]);

  useEffect(() => {
    const readerHost = readerHostRef.current;
    const readingHost = readingHostRef.current;
    return () => {
      clearHighlights(readerHost);
      clearHighlights(readingHost);
    };
  }, [readerHostRef, readingHostRef]);

  const locate = useCallback(
    (item: SearchItem, resultIdx: number) => {
      setActiveResult(resultIdx);
      if (item.blockId != null && mode === "reading") {
        const host = readingHostRef.current;
        clearHighlights(host);
        scrollToBlock(host, item.blockId);
        const blockEl = host?.querySelector<HTMLElement>(`[data-block-id="${item.blockId}"]`);
        if (blockEl) {
          const firstHit = highlightMatches(blockEl, needle);
          firstHit?.scrollIntoView({ block: "center" });
        }
        return;
      }

      onShowOriginal();
      requestAnimationFrame(() =>
        requestAnimationFrame(() => {
          const host = readerHostRef.current;
          clearHighlights(host);
          let container: HTMLElement | null;
          let scrollTarget: HTMLElement | null;
          if (item.page != null) {
            const page =
              host?.querySelector<HTMLElement>(`.pdf-page[data-page-number="${item.page}"]`) ??
              null;
            container = page?.querySelector<HTMLElement>(".textLayer") ?? page;
            scrollTarget = page;
          } else {
            container = item.element;
            scrollTarget = item.element;
          }
          if (!container) return;
          const firstHit = highlightMatches(container, needle);
          flashElement(container);
          (firstHit ?? scrollTarget ?? container).scrollIntoView({
            behavior: "smooth",
            block: "center",
          });
        }),
      );
    },
    [mode, needle, onShowOriginal, readerHostRef, readingHostRef],
  );

  const stepResult = (delta: number) => {
    if (results.length === 0) return;
    const next =
      activeResult < 0
        ? delta > 0
          ? 0
          : results.length - 1
        : (activeResult + delta + results.length) % results.length;
    locate(results[next], next);
  };

  return (
    <div className="panel-body">
      <div className="search-input-wrap">
        <div className="search-field">
          <input
            ref={inputRef}
            type="text"
            className="search-input"
            placeholder={mode === "reading" ? "在阅读内容与译文中搜索…" : "在正文中搜索…"}
            aria-label="在文档中搜索"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && results.length > 0) {
                event.preventDefault();
                stepResult(event.shiftKey ? -1 : 1);
              }
            }}
            disabled={!document}
          />
          {query && (
            <button
              type="button"
              className="search-clear-btn"
              title="清空搜索"
              aria-label="清空搜索"
              onClick={() => setQuery("")}
            >
              ×
            </button>
          )}
        </div>
        {document && needle && results.length > 0 && (
          <div className="search-nav-bar">
            <span className="search-count">
              {activeResult >= 0 ? `${activeResult + 1} / ${results.length}` : `找到 ${results.length} 处`}
            </span>
            <div className="search-nav-buttons">
              <button
                type="button"
                className="btn btn-small"
                title="上一处 (Shift+Enter)"
                aria-label="上一处匹配"
                onClick={() => stepResult(-1)}
              >
                ↑
              </button>
              <button
                type="button"
                className="btn btn-small"
                title="下一处 (Enter)"
                aria-label="下一处匹配"
                onClick={() => stepResult(1)}
              >
                ↓
              </button>
            </div>
          </div>
        )}
      </div>
      {!document && <div className="empty-hint">未打开文档</div>}
      {document && needle && results.length === 0 && (
        <div className="empty-hint">未找到匹配「{query.trim()}」的段落</div>
      )}
      {results.map((item, idx) => {
        const snippet = splitSnippet(item.text, needle);
        return (
          <div
            key={`${item.blockId ?? item.index}-${idx}`}
            className={`search-result${idx === activeResult ? " active" : ""}`}
            onClick={() => locate(item, idx)}
          >
            <span className="search-index">
              {item.page != null ? `P${item.page}` : `¶${item.index + 1}`}
            </span>
            <span className="search-snippet">
              {snippet.before}
              {snippet.match && <mark className="search-snippet-hit">{snippet.match}</mark>}
              {snippet.after}
            </span>
          </div>
        );
      })}
    </div>
  );
}
