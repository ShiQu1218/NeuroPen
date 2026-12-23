import type { AppProfile, AppProfileMode, PunctuationMode, SttLanguage } from "../store/useAppStore";

export const resolveAppProfile = (
  windowTitle: string,
  profiles: AppProfile[],
  mode: AppProfileMode,
): AppProfile | null => {
  if (!windowTitle) return null;
  const lower = windowTitle.toLowerCase();
  return (
    profiles.find(
      (p) =>
        p.enabled &&
        p.applyToModes.includes(mode) &&
        p.keywords.some((kw) => lower.includes(kw.toLowerCase())),
    ) ?? null
  );
};

export const applyPunctuationMode = (text: string, mode: PunctuationMode) => {
  const base = text.trim();
  if (!base || mode === "off") return base;
  let normalized = base.replace(/\s+/g, " ");
  if (mode === "aggressive") {
    normalized = normalized
      .replace(/([,;:，؛؛：、])\s*/g, "$1 ")
      .replace(/([.!?;。！？；])\s*/g, "$1\n");
  }
  return normalized;
};

const LIST_PREFIX_RE = /^(?:\(?\d{1,3}[.)]\s+|[-*+•]\s+)/;
const MATH_CONNECTOR_SPLIT_RE = /(所以|因此|故|則|于是|then|therefore|hence)/g;
const COMMON_TEX_COMMAND_RE =
  /\\(?:sqrt|frac|times|cdot|div|left|right|alpha|beta|gamma|delta|theta|lambda|mu|pi|sigma|omega|sum|prod|int|log|ln|sin|cos|tan|cot|sec|csc|leq|geq|neq|approx|pm|mp|to|infty|text)\b/;

const splitMarkdownListPrefix = (line: string) => {
  const match = line.match(/^([ \t]*(?:\(?\d{1,3}[.)]\s+|[-*+•]\s+))(.*)$/);
  if (!match) {
    return { prefix: "", content: line };
  }
  return {
    prefix: match[1],
    content: match[2],
  };
};

export const normalizePlainTextOutput = (text: string) =>
  text.replace(/\r\n?/g, "\n").trim();

export const normalizeStructuredText = (text: string) =>
  normalizePlainTextOutput(text);

export const normalizeSttEngine = (engine: string): "openAi" | "localWhisper" | "senseVoice" | "moonshine" | "qwen3Asr" => {
  switch (engine) {
    case "localWhisper":
    case "senseVoice":
    case "moonshine":
    case "qwen3Asr":
      return engine;
    default:
      return "openAi";
  }
};

export const normalizeSttLanguage = (language: unknown): SttLanguage => {
  switch (String(language ?? "").trim().toLowerCase()) {
    case "zh":
    case "en":
    case "ja":
    case "ko":
    case "de":
    case "fr":
    case "es":
    case "ru":
    case "ar":
    case "auto":
      return String(language).trim().toLowerCase() as SttLanguage;
    default:
      return "auto";
  }
};

const containsNonLatinScript = (text: string) =>
  /[\u3040-\u30FF\u3400-\u9FFF\uAC00-\uD7AF\u0400-\u04FF\u0600-\u06FF]/.test(text);

export const isLikelyUnexpectedEnglishTranslation = (original: string, refined: string) => {
  if (!containsNonLatinScript(original) || containsNonLatinScript(refined)) {
    return false;
  }
  const condensed = refined.replace(/\s+/g, "");
  if (!condensed) return false;
  const latinCount = (condensed.match(/[A-Za-z]/g) ?? []).length;
  return latinCount / condensed.length > 0.6;
};

export const stripWrappingQuotes = (text: string) => {
  const pairs: Array<[string, string]> = [
    ["「", "」"],
    ["『", "』"],
    ["\"", "\""],
    ["'", "'"],
  ];
  const trimmed = text.trim();
  for (const [left, right] of pairs) {
    if (trimmed.startsWith(left) && trimmed.endsWith(right) && trimmed.length > left.length + right.length) {
      return trimmed.slice(left.length, trimmed.length - right.length).trim();
    }
  }
  return trimmed;
};

export const looksLikeMarkdown = (text: string) =>
  /(^|\n)(#{1,6}\s|[-*+•]\s|\(?\d{1,3}[.)]\s|>\s|```|\|.+\|)/m.test(text);

export const looksLikeGfmMarkdown = (text: string) =>
  /(^|\n)\|.+\|(?:\n|\r\n?)\|?(?:\s*:?-+:?\s*\|)+\s*$|(^|\n)\s*[-*+]\s+\[(?: |x|X)\]\s+|~~[^~\n][\s\S]*?~~|(^|[\s(])(https?:\/\/|www\.)\S+|(^|\n)\[\^[^\]]+\]|\n\[\^[^\]]+\]:/m.test(
    text,
  );

export const looksLikeMathMarkdown = (text: string) =>
  /\{\\displaystyle\b|(^|[^\\])\$\$[\s\S]+?\$\$|(^|[^\\])\$[^$\n]+?\$|\\\((?:[\s\S]+?)\\\)|\\\[(?:[\s\S]+?)\\\]|\\begin\{[a-zA-Z*]+\}|\\(?:sqrt|frac|times|cdot|left|right|alpha|beta|gamma|delta|theta|lambda|mu|pi|sigma|omega|sum|prod|int|log|ln|sin|cos|tan|cot|sec|csc|leq|geq|neq|approx|pm|mp|to|infty|text)\b/m.test(
    text,
  );

const looksLikeMathSegment = (text: string) => {
  const trimmed = text.trim();
  if (!trimmed || trimmed.length > 180 || trimmed.includes("`")) {
    return false;
  }

  const hasCommand = COMMON_TEX_COMMAND_RE.test(trimmed);
  const hasOperator =
    /[=+\-*/^]|\\(?:times|cdot|frac|sqrt|left|right|div|leq|geq|neq|approx|pm|mp|to|infty)\b/.test(
      trimmed,
    );
  const hasOperand = /[0-9A-Za-z]/.test(trimmed) || /[πθλμσωα-ω]/i.test(trimmed);
  if ((!hasCommand && !hasOperator) || !hasOperand) {
    return false;
  }

  const cjkChars = trimmed.match(/[\u3040-\u30FF\u3400-\u9FFF\uAC00-\uD7AF]/g) ?? [];
  if (cjkChars.length > 2 && !trimmed.includes("\\text{")) {
    return false;
  }

  return true;
};

const NON_LATIN_BOUNDARY_RE = /[\u3000-\u30FF\u3400-\u9FFF\uAC00-\uD7AF\uFF00-\uFFEF]/;
const MATH_WORD_RE = /^(?:sin|cos|tan|cot|sec|csc|log|exp|lim|max|min|mod|gcd|lcm|det)$/i;
const PROSE_WORD_RE = /^(?:[a-z]{3,}|is|of|to|in|on|at|by|we|if|or|so|as|be|it|an|no|my|do|go|up|us|he|me|am)$/i;

/**
 * Text without delimiters is only treated as a formula when it cannot be read as
 * prose, a date, a phone number, a URL, a path or a slash/hyphen word.
 */
const isBareMath = (text: string) => {
  if (
    !looksLikeMathSegment(text) ||
    NON_LATIN_BOUNDARY_RE.test(text) ||
    /:\/\/|www\.|[@"]|[A-Za-z]:\\|\s[aI]$/.test(text) ||
    text.split("{").length !== text.split("}").length
  ) {
    return false;
  }
  if (
    !COMMON_TEX_COMMAND_RE.test(text) &&
    !/[0-9A-Za-z)\]}]\s*[=^+*]\s*[-\\({0-9A-Za-z]/.test(text)
  ) {
    return false;
  }
  const words =
    text
      .replace(/\\(?:text|mathrm|mathbf|operatorname|begin|end)\*?\{[^}]*\}|_\{[^}]*\}|\\[A-Za-z]+/g, " ")
      .match(/[A-Za-z]+/g) ?? [];
  return !words.some((word) => PROSE_WORD_RE.test(word) && !MATH_WORD_RE.test(word));
};

/** Rewrites Wikipedia's copied `{\displaystyle …}` notation as inline math. */
const rewriteDisplaystyle = (line: string) => {
  const prefix = "{\\displaystyle";
  let result = "";
  let cursor = 0;
  for (;;) {
    const start = line.indexOf(prefix, cursor);
    if (start < 0) break;
    let end = start;
    let depth = 0;
    do {
      if (line[end] === "{") depth += 1;
      if (line[end] === "}") depth -= 1;
      end += 1;
    } while (depth > 0 && end < line.length);
    const inner = line.slice(start + prefix.length, end - 1).trim();
    if (depth > 0 || !inner || line[start - 1] === "$") {
      result += line.slice(cursor, end);
    } else {
      result += `${line.slice(cursor, start)}$${inner}$`;
    }
    cursor = end;
  }
  return result + line.slice(cursor);
};

const findNextUnescapedDollar = (text: string, fromIndex: number) => {
  for (let index = fromIndex; index < text.length; index += 1) {
    if (text[index] === "$" && text[index - 1] !== "\\") {
      return index;
    }
  }
  return -1;
};

const unwrapInvalidInlineMath = (line: string) => {
  let cursor = 0;
  let result = "";

  while (cursor < line.length) {
    const start = findNextUnescapedDollar(line, cursor);
    if (start < 0) {
      result += line.slice(cursor);
      break;
    }

    const end = findNextUnescapedDollar(line, start + 1);
    if (end < 0) {
      result += line.slice(cursor);
      break;
    }

    result += line.slice(cursor, start);
    const content = line.slice(start + 1, end);
    result += looksLikeMathSegment(content) ? `$${content}$` : content;
    cursor = end + 1;
  }

  return result;
};

const splitMathTailSuffix = (text: string) => {
  let end = text.length;
  while (end > 0) {
    const ch = text[end - 1];
    if (/\s/.test(ch) || "*：:，,。；;!！?？".includes(ch)) {
      end -= 1;
      continue;
    }
    break;
  }
  return {
    core: text.slice(0, end),
    suffix: text.slice(end),
  };
};

const MATH_END_RE = /\s+|(?=[\u3000-\u30FF\u3400-\u9FFF\uAC00-\uD7AF\uFF00-\uFFEF])|$/g;

const wrapBareMath = (segment: string): string => {
  if (segment.includes("$") || !/\\[A-Za-z]|[=^+*]/.test(segment)) {
    return segment;
  }

  for (let index = 0; index < segment.length; index += 1) {
    // Only start at a token boundary, never in the middle of a word, URL or path.
    if (
      !/\\[A-Za-z]|[0-9A-Za-z]/.test(segment.slice(index, index + 2)) ||
      !/[\\0-9A-Za-z]/.test(segment[index]) ||
      /[\w\\./:=&?%@+*^-]/.test(segment[index - 1] ?? "")
    ) {
      continue;
    }

    const tail = segment.slice(index);
    const ends = [...tail.slice(0, 200).matchAll(MATH_END_RE)].map((match) => match.index);
    for (const end of ends.reverse()) {
      const { core } = splitMathTailSuffix(tail.slice(0, end));
      if (isBareMath(core)) {
        return `${segment.slice(0, index)}$${core}$${wrapBareMath(tail.slice(core.length))}`;
      }
    }
  }

  return segment;
};

const normalizeMalformedMathLines = (text: string) => {
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  let inCodeFence = false;
  let inDollarDisplayFence = false;
  let inBracketDisplayFence = false;

  return lines
    .map((line) => {
      if (line.trimStart().startsWith("```")) {
        inCodeFence = !inCodeFence;
        return line;
      }
      if (inCodeFence) {
        return line;
      }

      const trimmedLine = line.trim();
      if (trimmedLine === "$$") {
        inDollarDisplayFence = !inDollarDisplayFence;
        return line;
      }
      if (inDollarDisplayFence) {
        return line;
      }

      if (trimmedLine.startsWith("\\[") && !trimmedLine.includes("\\]")) {
        inBracketDisplayFence = true;
        return line;
      }
      if (inBracketDisplayFence) {
        if (trimmedLine.includes("\\]")) {
          inBracketDisplayFence = false;
        }
        return line;
      }

      if (line.includes("$$") || line.includes("\\[")) {
        return line;
      }

      const { prefix, content } = splitMarkdownListPrefix(line);
      const repairedInlineMath = unwrapInvalidInlineMath(rewriteDisplaystyle(content));
      const repairedContent = repairedInlineMath
        .split(MATH_CONNECTOR_SPLIT_RE)
        .map((segment, index) => (index % 2 === 1 ? segment : wrapBareMath(segment)))
        .join("");
      return `${prefix}${repairedContent}`;
    })
    .join("\n");
};

const countUnescapedDollars = (text: string) => {
  let count = 0;
  for (let index = 0; index < text.length; index += 1) {
    if (text[index] === "$" && text[index - 1] !== "\\") {
      count += 1;
    }
  }
  return count;
};

const unwrapRedundantMathWrapper = (math: string) => {
  let normalized = math.trim();

  while (true) {
    if (
      normalized.startsWith("$") &&
      normalized.endsWith("$") &&
      !normalized.startsWith("$$") &&
      !normalized.endsWith("$$") &&
      countUnescapedDollars(normalized) === 2
    ) {
      normalized = normalized.slice(1, -1).trim();
      continue;
    }

    if (normalized.startsWith("\\(") && normalized.endsWith("\\)")) {
      normalized = normalized.slice(2, -2).trim();
      continue;
    }

    break;
  }

  return normalized;
};

export const normalizePreviewMathExpression = (math: string) =>
  unwrapRedundantMathWrapper(
    math
    .replace(/\r\n?/g, "\n")
    .replace(/\u00a0/g, " ")
    .split("\n")
    .map((line) => line.trim())
    .join("\n")
    .trim(),
  );

/**
 * Normalise math blocks for preview KaTeX compatibility before markdown rendering.
 * Two problems are addressed:
 *
 * 1. **Single-line `$$…$$` display math.**
 *    LLMs often mix `$$formula$$` with surrounding list indentation or prose.  Rewriting
 *    those lines into a block-safe `$$\n...\n$$` form keeps the formula isolated so the
 *    markdown parser cannot merge it into adjacent text before KaTeX auto-render runs.
 *
 * 2. **Standalone `$…$` on its own line.**
 *    When consecutive lines each contain a single `$…$` block, markdown collapses
 *    them into one prose paragraph.  Promoting standalone `$…$` lines to display math
 *    (`$$`) keeps them as separate block-level formulas for the preview.
 *
 * In both cases the output is multi-line `$$\ncontent\n$$` with preserved indentation
 * and surrounding blank lines for clean block separation.  Code-fenced regions are
 * left untouched.
 */
export const normalizeMathBlocks = (text: string): string => {
  const lines = normalizeMalformedMathLines(text).replace(/\r\n?/g, "\n").split("\n");
  let inCodeFence = false;
  const result: string[] = [];
  let inDollarDisplayFence = false;
  let bracketDisplay:
    | {
        indent: string;
        contentLines: string[];
        rawLines: string[];
      }
    | null = null;

  const pushDisplayBlock = (indent: string, contentLines: string[]) => {
    // Blank line before the block when the preceding line is non-blank.
    if (result.length > 0 && result[result.length - 1].trim() !== "") {
      result.push("");
    }
    result.push(`${indent}$$`);
    contentLines.forEach((contentLine) => {
      result.push(contentLine);
    });
    result.push(`${indent}$$`);
    result.push(""); // blank line after
  };

  for (const line of lines) {
    if (bracketDisplay) {
      bracketDisplay.rawLines.push(line);
      const closeIndex = line.indexOf("\\]");
      if (closeIndex >= 0) {
        const beforeClose = line.slice(0, closeIndex).trimEnd();
        if (beforeClose.trim()) {
          bracketDisplay.contentLines.push(beforeClose);
        }
        pushDisplayBlock(bracketDisplay.indent, bracketDisplay.contentLines);
        bracketDisplay = null;
      } else {
        bracketDisplay.contentLines.push(line);
      }
      continue;
    }

    if (line.trimStart().startsWith("```")) {
      inCodeFence = !inCodeFence;
      result.push(line);
      continue;
    }
    if (inCodeFence) {
      result.push(line);
      continue;
    }

    if (line.trim() === "$$") {
      inDollarDisplayFence = !inDollarDisplayFence;
      result.push(line);
      continue;
    }

    if (inDollarDisplayFence) {
      result.push(line);
      continue;
    }

    const matchBracketDisplaySingleLine = line.match(/^([ \t]*)\\\[(.+?)\\\][ \t]*$/);
    if (matchBracketDisplaySingleLine) {
      pushDisplayBlock(matchBracketDisplaySingleLine[1], [
        `${matchBracketDisplaySingleLine[1]}${matchBracketDisplaySingleLine[2].trim()}`,
      ]);
      continue;
    }

    const matchBracketDisplayStart = line.match(/^([ \t]*)\\\[(.*)$/);
    if (matchBracketDisplayStart) {
      const contentAfterOpen = matchBracketDisplayStart[2].trim();
      bracketDisplay = {
        indent: matchBracketDisplayStart[1],
        contentLines: contentAfterOpen
          ? [`${matchBracketDisplayStart[1]}${contentAfterOpen}`]
          : [],
        rawLines: [line],
      };
      continue;
    }

    const normalizedLine = line.replace(/\\\((.+?)\\\)/g, (_, content: string) => `$${content.trim()}$`);
    const trimmedNormalizedLine = normalizedLine.trim();

    if (
      trimmedNormalizedLine &&
      !LIST_PREFIX_RE.test(trimmedNormalizedLine) &&
      !trimmedNormalizedLine.includes("$") &&
      isBareMath(trimmedNormalizedLine)
    ) {
      pushDisplayBlock("", [trimmedNormalizedLine]);
      continue;
    }

    // Case 1: Single-line $$...$$ display math → multi-line format.
    // The non-greedy `.+?` avoids false matches on lines like `$$a$$ text $$b$$`.
    const matchDouble = normalizedLine.match(/^([ \t]*)\$\$(.+?)\$\$[ \t]*$/);
    if (matchDouble) {
      pushDisplayBlock(matchDouble[1], [`${matchDouble[1]}${matchDouble[2].trim()}`]);
      continue;
    }

    // Case 2: Standalone $...$ inline math (sole content on the line) → promote to
    // display math.  `[^$]+` ensures we only match a single $…$ pair and avoids
    // matching `$$` or lines with multiple inline-math blocks.
    const matchSingle = normalizedLine.match(/^([ \t]*)\$([^$]+)\$[ \t]*$/);
    if (matchSingle) {
      pushDisplayBlock(matchSingle[1], [`${matchSingle[1]}${matchSingle[2].trim()}`]);
      continue;
    }

    result.push(normalizedLine);
  }

  if (bracketDisplay) {
    result.push(...bracketDisplay.rawLines);
  }

  return result.join("\n").replace(/\n{3,}/g, "\n\n");
};

export const buildSelectionFingerprint = (
  selectionText: string,
  anchorX?: number | null,
  anchorY?: number | null,
) => {
  void anchorX;
  void anchorY;
  // Selection quick-action dedupe should track the highlighted text itself.
  // Cursor release coordinates are too unstable because clicks on preview or
  // other UI surfaces can move the pointer while the original selection stays.
  return (selectionText || "__selection__").trim();
};
