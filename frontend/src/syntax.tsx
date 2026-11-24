import type { CSSProperties } from "react";
import type { BlockSpan, SpanKind } from "./structure";

/** Bracket Pair Colorizer style palette: one colour per nesting depth, cycled.
 *  An opening bracket/tag and its matching close share the depth, and keys at
 *  that level reuse the colour, so structure reads the same in any file. */
export const DEPTH_COLORS = ["#0077aa", "#b07d00", "#a626a4", "#008484", "#d1495b", "#5f6caf"];

export const VALUE_COLORS: Partial<Record<SpanKind, string>> = {
  string: "#a31515",
  number: "#098658",
  boolean: "#7c3aed",
  null: "#7c3aed",
  comment: "#8a8f98",
};

export function spanColor(kind: SpanKind, depth: number): string | undefined {
  if (kind === "bracket" || kind === "key" || kind === "tag") {
    return DEPTH_COLORS[depth % DEPTH_COLORS.length];
  }
  return VALUE_COLORS[kind];
}

export function spanStyle(span: BlockSpan): CSSProperties | undefined {
  const color = spanColor(span.kind, span.depth);
  if (!color && span.kind !== "key") return undefined;
  return { color, fontWeight: span.kind === "key" ? 600 : undefined };
}

export function LineSpans({ spans, text }: { spans?: BlockSpan[]; text: string }) {
  if (!spans || spans.length === 0) return <>{text}</>;
  return (
    <>
      {spans.map((span, index) => (
        <span key={index} style={spanStyle(span)}>
          {span.text}
        </span>
      ))}
    </>
  );
}