export interface ReplacementRule {
  from: string;
  to: string;
}

export const MAX_CORRECTABLE_LENGTH = 80;
const MAX_VOCABULARY_TERM_LENGTH = 40;

// Scripts written without spaces (or with attached particles) have no word boundaries.
const WORD_CHAR = String.raw`(?![\p{scx=Han}\p{scx=Hiragana}\p{scx=Katakana}\p{scx=Hangul}\p{scx=Thai}])[\p{L}\p{M}\p{N}_]`;
const IS_WORD_CHAR = new RegExp(`^${WORD_CHAR}`, "u");
const TRAILING_PUNCTUATION = String.raw`[\s.,!?。，！？]*`;

const escapeRegExp = (value: string) => value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const sameText = (left: string, right: string) => left.toLowerCase() === right.toLowerCase();

const usableRules = (rules: ReplacementRule[]) =>
  rules
    .map((rule) => ({ from: rule.from.trim(), to: rule.to }))
    .filter((rule) => rule.from && rule.to);

// Upper-casing the lower case folds like the regex `i` flag does for sigma, long s and sharp s.
const fold = (value: string) => value.toLowerCase().toUpperCase();

/** Usable rules that occur in the text, longest first. Skipping the rest keeps large rule lists fast. */
function candidateRules(text: string, rules: ReplacementRule[]) {
  const folded = fold(text);
  return usableRules(rules)
    .filter((rule) => folded.includes(fold(rule.from)))
    .sort((a, b) => b.from.length - a.from.length);
}

/** The replacement, when the whole utterance is one rule. */
export function matchReplacementUtterance(text: string, rules: ReplacementRule[]): string | undefined {
  const utterance = text.trim();
  return candidateRules(utterance, rules)
    .find((rule) => new RegExp(`^${escapeRegExp(rule.from)}${TRAILING_PUNCTUATION}$`, "iu").test(utterance))
    ?.to;
}

const isWordCharAt = (chars: string[], index: number) => IS_WORD_CHAR.test(chars[index] ?? "");

export function applyReplacementRules(text: string, rules: ReplacementRule[]): string {
  const whole = matchReplacementUtterance(text, rules);
  if (whole !== undefined) return whole;
  // One scan per rule: a single alternation with per-branch lookarounds is far slower.
  const hits: { start: number; end: number; to: string }[] = [];
  for (const { from, to } of candidateRules(text, rules)) {
    const chars = Array.from(from);
    const boundBefore = isWordCharAt(chars, 0);
    const boundAfter = isWordCharAt(chars, chars.length - 1);
    const pattern = new RegExp(escapeRegExp(from), "giu");
    for (let match = pattern.exec(text); match; match = pattern.exec(text)) {
      const start = match.index;
      const end = start + match[0].length;
      // Two code units back covers a surrogate pair.
      const before = Array.from(text.slice(Math.max(0, start - 2), start));
      const after = Array.from(text.slice(end, end + 2));
      if (!(boundBefore && isWordCharAt(before, before.length - 1)) && !(boundAfter && isWordCharAt(after, 0))) {
        hits.push({ start, end, to });
      }
      // Overlapping occurrences count too: an earlier one may fail its boundary.
      pattern.lastIndex = start + (text.codePointAt(start)! > 0xffff ? 2 : 1);
    }
  }
  // Leftmost, then longest (the sort is stable). Output is never scanned again.
  hits.sort((a, b) => a.start - b.start);
  let output = "";
  let copied = 0;
  for (const hit of hits) {
    if (hit.start < copied) continue;
    output += text.slice(copied, hit.start) + hit.to;
    copied = hit.end;
  }
  return output + text.slice(copied);
}

/** Why an edited list cannot be saved without losing a row. */
export function findRuleProblem(rules: ReplacementRule[]): "incomplete" | "duplicate" | undefined {
  if (rules.some((rule) => !rule.from.trim() || !rule.to)) return "incomplete";
  const unique = new Set(rules.map((rule) => rule.from.trim().toLowerCase()));
  return unique.size < rules.length ? "duplicate" : undefined;
}

/** Adds a rule, replacing the one with the same `from` in place. */
export function upsertReplacementRule(rules: ReplacementRule[], rule: ReplacementRule): ReplacementRule[] {
  const next = { from: rule.from.trim(), to: rule.to };
  if (!next.from || !next.to) return rules;
  const index = rules.findIndex((item) => sameText(item.from, next.from));
  return index < 0 ? [...rules, next] : rules.map((item, i) => (i === index ? next : item));
}

export function addCorrectedTerm(terms: string[], term: string): string[] {
  const next = term.trim();
  const eligible = next.length > 0 && next.length <= MAX_VOCABULARY_TERM_LENGTH && !/[\r\n,]/.test(next);
  return eligible && !terms.some((item) => sameText(item, next)) ? [...terms, next] : terms;
}

export function isCorrectableSelection(text: string): boolean {
  const value = text.trim();
  return value.length > 0 && value.length <= MAX_CORRECTABLE_LENGTH && !/[\r\n]/.test(value);
}
