import { memo, useCallback, useEffect, useMemo, useState } from "react";
import type { CSSProperties, RefObject } from "react";
import { CONTENT_KINDS } from "../structure";
import type { DocumentStructure, StructuredBlock } from "../structure";
import type { BlockTranslation, ReadingFontFamily, ReadingWidthPreset } from "../types";
import {
  READING_FONT_DEFAULT,
  READING_FONT_MAX,
  READING_FONT_MIN,
  clampFontSize,
  nextFontSize,
} from "./readingSettings";
import { LineSpans } from "../syntax";

const FONT_SIZE_KEY = "scholarust.reading.fontSize";
const SHOW_TRANSLATION_KEY = "scholarust.reading.showTranslation";

const WIDTH_VALUES: Record<ReadingWidthPreset, string> = {
  narrow: "38rem",
  standard: "46rem",
  wide: "58rem",
  full: "100%",
};

const FONT_FAMILY_VALUES: Record<ReadingFontFamily, string> = {
  sans: '"Segoe UI", "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", sans-serif',
  serif: 'Georgia, "Noto Serif SC", "Source Han Serif SC", "Songti SC", "SimSun", serif',
};

interface Props {
  title: string;
  structure: DocumentStructure | null;
  loading: boolean;
  extractProgress: { done: number; total: number } | null;
  translations: Record<number, BlockTranslation>;
  batchRunning: boolean;
  fontSize?: number;
  onFontSizeChange?: (size: number) => void;
  showTranslation?: boolean;
  onShowTranslationChange?: (show: boolean) => void;
  lineHeight?: number;
  maxWidth?: ReadingWidthPreset;
  fontFamily?: ReadingFontFamily;
  onTranslateBlock: (block: StructuredBlock) => void;
  onTranslateContent: () => Promise<void>;
  onCancel: () => void;
  onCancelBatch: () => void;
  hostRef?: RefObject<HTMLDivElement>;
}

function readStoredFontSize(): number {
  try {
    const raw = window.localStorage.getItem(FONT_SIZE_KEY);
    if (!raw || !raw.trim()) return READING_FONT_DEFAULT;
    const value = Number(raw);
    return Number.isFinite(value) ? clampFontSize(value) : READING_FONT_DEFAULT;
  } catch {
    return READING_FONT_DEFAULT;
  }
}

function readStoredShowTranslation(): boolean {
  try {
    return window.localStorage.getItem(SHOW_TRANSLATION_KEY) !== "false";
  } catch {
    return true;
  }
}

const ReadingBlock = memo(function ReadingBlock({
  block,
  translation,
  showTranslation,
  onTranslate,
}: {
  block: StructuredBlock;
  translation?: BlockTranslation;
  showTranslation: boolean;
  onTranslate: (block: StructuredBlock) => void;
}) {
  const [copied, setCopied] = useState(false);

  if (block.kind === "figure") {
    if (block.html) {
      return (
        <div
          className="reading-figure reading-rich"
          data-block-id={block.id}
          dangerouslySetInnerHTML={{ __html: block.html }}
        />
      );
    }
    return block.image ? (
      <figure className="reading-figure" data-block-id={block.id}>
        <img src={block.image} alt={block.caption ?? "文档图表"} loading="lazy" decoding="async" />
        {block.caption && <figcaption>{block.caption}</figcaption>}
      </figure>
    ) : null;
  }

  const copyTranslation = async () => {
    const text = translation?.result?.result;
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    } catch {
      setCopied(false);
    }
  };

  const content = block.html ? (
    <div className="reading-text reading-rich" dangerouslySetInnerHTML={{ __html: block.html }} />
  ) : block.kind === "title" ? (
    <h1 className="reading-text">{block.text}</h1>
  ) : block.kind === "heading" ? (
    block.level <= 1 ? (
      <h2 className="reading-text">{block.text}</h2>
    ) : (
      <h3 className="reading-text">{block.text}</h3>
    )
  ) : block.kind === "line" ? (
    <div
      className="reading-text reading-line"
      style={{ paddingLeft: `${block.indent ?? 0}ch` }}
    >
      <LineSpans spans={block.spans} text={block.text} />
    </div>
  ) : (
    <p className="reading-text">{block.text}</p>
  );

  const hasDoneTranslation = translation?.status === "done" && !!translation.result?.result;

  return (
    <div
      className={`reading-block reading-translatable reading-kind-${block.kind}`}
      data-block-id={block.id}
    >
      {CONTENT_KINDS.includes(block.kind) && translation?.status !== "loading" && (
        <button
          type="button"
          className={`block-translate-btn${hasDoneTranslation ? " translated" : ""}`}
          title={hasDoneTranslation ? "重新翻译这一段" : "翻译这一段"}
          onClick={() => onTranslate(block)}
        >
          译
        </button>
      )}
      {content}
      {showTranslation && translation?.status === "done" && translation.result && (
        <div className="reading-translation">
          <span>{translation.result.result}</span>
          <button
            type="button"
            className="reading-copy-btn"
            title="复制译文"
            onClick={() => void copyTranslation()}
          >
            {copied ? "已复制" : "复制"}
          </button>
        </div>
      )}
      {translation?.status === "loading" && (
        <div className="reading-translating">
          <span className="spinner" /> 正在翻译…
        </div>
      )}
      {translation?.status === "error" && (
        <div className="reading-error">
          翻译失败：{translation.message ?? "未知错误"}{" "}
          <button type="button" className="btn btn-small" onClick={() => onTranslate(block)}>
            重试
          </button>
        </div>
      )}
    </div>
  );
});

export default function ReadingView({
  title,
  structure,
  loading,
  extractProgress,
  translations,
  batchRunning,
  fontSize: controlledFontSize,
  onFontSizeChange,
  showTranslation: controlledShowTranslation,
  onShowTranslationChange,
  lineHeight = 1.85,
  maxWidth = "standard",
  fontFamily = "sans",
  onTranslateBlock,
  onTranslateContent,
  onCancel,
  onCancelBatch,
  hostRef,
}: Props) {
  const [localFontSize, setLocalFontSize] = useState(readStoredFontSize);
  const [localShowTranslation, setLocalShowTranslation] = useState(readStoredShowTranslation);
  const [noticeDismissed, setNoticeDismissed] = useState(false);

  const fontSize = controlledFontSize != null ? clampFontSize(controlledFontSize) : localFontSize;
  const showTranslation = controlledShowTranslation ?? localShowTranslation;

  const updateFontSize = useCallback(
    (next: number) => {
      const clamped = clampFontSize(next);
      setLocalFontSize(clamped);
      try {
        window.localStorage.setItem(FONT_SIZE_KEY, String(clamped));
      } catch {
        /* ignore storage failures */
      }
      onFontSizeChange?.(clamped);
    },
    [onFontSizeChange],
  );

  const updateShowTranslation = useCallback(
    (next: boolean) => {
      setLocalShowTranslation(next);
      try {
        window.localStorage.setItem(SHOW_TRANSLATION_KEY, String(next));
      } catch {
        /* ignore storage failures */
      }
      onShowTranslationChange?.(next);
    },
    [onShowTranslationChange],
  );

  useEffect(() => {
    setNoticeDismissed(false);
  }, [structure]);

  const blocks = useMemo(() => structure?.blocks ?? [], [structure]);
  const contentBlocks = useMemo(
    () => blocks.filter((block) => CONTENT_KINDS.includes(block.kind)),
    [blocks],
  );
  const doneCount = contentBlocks.filter(
    (block) => translations[block.id]?.status === "done",
  ).length;
  // An errored or still-loading block is not "done", so the batch button stays
  // alive for a retry instead of claiming everything is translated.
  const allDone = contentBlocks.length > 0 && doneCount === contentBlocks.length;

  const handleTranslateBlock = useCallback(
    (block: StructuredBlock) => {
      if (!showTranslation) updateShowTranslation(true);
      onTranslateBlock(block);
    },
    [onTranslateBlock, showTranslation, updateShowTranslation],
  );

  const handleTranslateContent = async () => {
    if (!showTranslation) updateShowTranslation(true);
    await onTranslateContent();
  };

  const readingStyle = {
    "--reading-font-size": `${fontSize}px`,
    "--reading-line-height": String(lineHeight),
    "--reading-max-width": WIDTH_VALUES[maxWidth],
    "--reading-font-family": FONT_FAMILY_VALUES[fontFamily],
  } as CSSProperties;

  return (
    <div className={`reading reading-width-${maxWidth}`} ref={hostRef}>
      <div className="reading-toolbar">
        <div className="reading-toolbar-title" title={title}>
          {title}
        </div>
        <div className="reading-toolbar-actions">
          <button
            type="button"
            className="btn btn-small"
            onClick={() => updateFontSize(nextFontSize(fontSize, -1))}
            disabled={fontSize <= READING_FONT_MIN}
            title="减小字号 (Ctrl+-)"
          >
            A-
          </button>
          <span className="reading-font-label">{fontSize}</span>
          <button
            type="button"
            className="btn btn-small"
            onClick={() => updateFontSize(nextFontSize(fontSize, 1))}
            disabled={fontSize >= READING_FONT_MAX}
            title="增大字号 (Ctrl+=)"
          >
            A+
          </button>
          <label className="reading-toggle">
            <input
              type="checkbox"
              checked={showTranslation}
              onChange={(event) => updateShowTranslation(event.target.checked)}
            />
            译文
          </label>
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => void handleTranslateContent()}
            disabled={batchRunning || allDone || contentBlocks.length === 0}
          >
            {batchRunning ? (
              <>
                <span className="spinner" /> 翻译中 {doneCount}/{contentBlocks.length}
              </>
            ) : allDone ? (
              "正文已全部翻译"
            ) : doneCount > 0 ? (
              `继续翻译 (${doneCount}/${contentBlocks.length})`
            ) : (
              "翻译正文"
            )}
          </button>
          {batchRunning && (
            <button
              type="button"
              className="btn btn-small btn-danger"
              onClick={onCancelBatch}
              title="停止批量翻译，已完成的译文会保留"
            >
              取消
            </button>
          )}
        </div>
      </div>

      {loading ? (
        <div className="bilingual-loading">
          <span className="spinner spinner-lg" />
          <div>
            {extractProgress
              ? `正在解析文档… ${extractProgress.done}/${extractProgress.total}`
              : "正在解析文档…"}
          </div>
          <button type="button" className="btn btn-small" onClick={onCancel}>
            取消解析
          </button>
        </div>
      ) : (
        <>
          {structure?.notice && !noticeDismissed && (
            <div className="reading-notice">
              <span>{structure.notice}</span>
              <button
                type="button"
                className="btn btn-small"
                onClick={() => setNoticeDismissed(true)}
              >
                知道了
              </button>
            </div>
          )}

          <div className="reading-article" style={readingStyle}>
            {blocks.length === 0 && (
              <div className="empty-hint">未解析到可阅读的内容块，请回到原文视图查看</div>
            )}

            {blocks.map((block) => (
              <ReadingBlock
                key={block.id}
                block={block}
                translation={translations[block.id]}
                showTranslation={showTranslation}
                onTranslate={handleTranslateBlock}
              />
            ))}
          </div>
        </>
      )}
    </div>
  );
}
