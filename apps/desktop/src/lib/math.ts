import katex from 'katex';
import type { TokenizerAndRendererExtension, Token } from 'marked';

const MATH_OPEN = '\ue000';
const MATH_CLOSE = '\ue001';
const MATH_PROTECT_RE = /\$\$.+?\$\$|(?<![\\$])\$(?!\s)(?:[^$\n\\]|\\.)+?(?<!\s)\$(?![\d$])/gs;
const MATH_SLOT_RE = new RegExp(`${MATH_OPEN}(\\d+)${MATH_CLOSE}`, 'g');
const BLOCK_MATH_RE = /^ {0,3}\$\$([\s\S]+?)\$\$[ \t]*(?:\n+|$)/;
const INLINE_DISPLAY_MATH_RE = /^\$\$([\s\S]+?)\$\$/;
const INLINE_MATH_RE = /^\$(?!\s)((?:[^$\n\\]|\\.)+?)(?<!\s)\$(?![\d$])/;
const MATH_OPERATOR_RE = /[=+\-*/^_\\<>]/;
const CURRENCY_PROSE_RE = /\b(?:und|oder|bis|to|and|or|pro|per|je|eur|usd)\b/i;
const PURE_NUMBER_RE = /^\d[\d.,\s]*$/;

export interface ProtectedMath {
  text: string;
  formulas: string[];
}

export function isLikelyCurrencyContent(inner: string): boolean {
  const trimmed = inner.trim();
  if (!trimmed) return true;
  if (PURE_NUMBER_RE.test(trimmed)) return true;
  return CURRENCY_PROSE_RE.test(trimmed) && !MATH_OPERATOR_RE.test(trimmed);
}

export function protectMathExpressions(text: string): ProtectedMath {
  if (text.includes(MATH_OPEN) || text.includes(MATH_CLOSE)) {
    return { text, formulas: [] };
  }
  const formulas: string[] = [];
  const replaced = text.replace(MATH_PROTECT_RE, (match) => {
    const isSingle = match.startsWith('$') && !match.startsWith('$$');
    if (isSingle && isLikelyCurrencyContent(match.slice(1, -1))) {
      return match;
    }
    const idx = formulas.length;
    formulas.push(match);
    return `${MATH_OPEN}${idx}${MATH_CLOSE}`;
  });
  return { text: replaced, formulas };
}

export function restoreMathExpressions(text: string, formulas: string[]): string {
  if (formulas.length === 0) return text;
  return text.replace(MATH_SLOT_RE, (_match, rawIdx: string) => formulas[Number(rawIdx)] ?? '');
}

export function renderKatex(expression: string, displayMode: boolean): string {
  return katex.renderToString(expression.trim(), {
    displayMode,
    throwOnError: false,
    trust: false,
    strict: 'ignore',
    output: 'htmlAndMathml',
  });
}

function prevEndsWithEscapeOrDigit(tokens: Token[] | undefined): boolean {
  const prev = tokens?.[tokens.length - 1];
  if (!prev || prev.type !== 'text') return false;
  return /[\\$\d]$/.test(prev.raw);
}

function findNextDollar(src: string): number {
  const idx = src.indexOf('$');
  return idx === -1 ? -1 : idx;
}

function createBlockMathExtension(): TokenizerAndRendererExtension {
  return {
    name: 'blockMath',
    level: 'block',
    start(src: string) {
      const idx = src.indexOf('$$');
      return idx === -1 ? undefined : idx;
    },
    tokenizer(src: string) {
      const match = BLOCK_MATH_RE.exec(src);
      if (!match) return undefined;
      return {
        type: 'blockMath',
        raw: match[0],
        text: match[1].trim(),
      };
    },
    renderer(token) {
      return `<div class="katex-block">${renderKatex(String(token.text ?? ''), true)}</div>\n`;
    },
  };
}

function matchInlineMath(src: string, tokens: Token[] | undefined) {
  const displayMatch = INLINE_DISPLAY_MATH_RE.exec(src);
  if (displayMatch) {
    return { raw: displayMatch[0], text: displayMatch[1].trim(), display: true };
  }
  if (prevEndsWithEscapeOrDigit(tokens)) return undefined;
  const inlineMatch = INLINE_MATH_RE.exec(src);
  if (!inlineMatch || isLikelyCurrencyContent(inlineMatch[1])) return undefined;
  return { raw: inlineMatch[0], text: inlineMatch[1].trim(), display: false };
}

function createInlineMathExtension(): TokenizerAndRendererExtension {
  return {
    name: 'inlineMath',
    level: 'inline',
    start(src: string) {
      const idx = findNextDollar(src);
      return idx === -1 ? undefined : idx;
    },
    tokenizer(src: string, tokens: Token[]) {
      const matched = matchInlineMath(src, tokens);
      if (!matched) return undefined;
      return {
        type: 'inlineMath',
        raw: matched.raw,
        text: matched.text,
        display: matched.display,
      };
    },
    renderer(token) {
      return renderKatex(String(token.text ?? ''), Boolean(token.display));
    },
  };
}

export function createMathExtensions(): TokenizerAndRendererExtension[] {
  return [createBlockMathExtension(), createInlineMathExtension()];
}
