import { marked, type Token, type Tokens } from 'marked';
import { protectMathExpressions, restoreMathExpressions } from './math';

const BULLET = '•';
const HTML_BREAK_RE = /<br\s*\/?>/gi;
const HTML_TAG_RE = /<[^>]+>/g;
const SCHEME_PREFIX_RE = /^[a-z][a-z0-9+.-]*:\/\//i;
const CONTACT_PREFIX_RE = /^(?:mailto|tel):/i;

function bareAddress(address: string): string {
  return address.replace(SCHEME_PREFIX_RE, '').replace(/\/+$/, '').toLowerCase();
}

function formatLinkText(token: Tokens.Link): string {
  const text = inlineTokensToText(token.tokens);
  const href = token.href || '';
  const address = href.replace(CONTACT_PREFIX_RE, '');
  if (!href || bareAddress(text) === bareAddress(address)) {
    return text || address;
  }
  return text ? `${text} (${address})` : address;
}

function inlineHtmlToText(raw: string): string {
  if (HTML_BREAK_RE.test(raw)) {
    HTML_BREAK_RE.lastIndex = 0;
    return '\n';
  }
  return raw.replace(HTML_TAG_RE, '');
}

function tokenText(token: Token): string {
  return 'text' in token && typeof token.text === 'string' ? token.text : '';
}

const INLINE_HANDLERS: Partial<Record<string, (token: Token) => string>> = {
  link: (token) => formatLinkText(token as Tokens.Link),
  image: (token) => (token as Tokens.Image).text || '',
  br: () => '\n',
  codespan: tokenText,
  escape: tokenText,
  html: (token) => inlineHtmlToText(token.raw),
  text: (token) => tokenText(token).replace(/\n/g, ' '),
};

function hasChildTokens(token: Token): token is Token & { tokens: Token[] } {
  return 'tokens' in token && Array.isArray(token.tokens);
}

function inlineTokenToText(token: Token): string {
  const handler = INLINE_HANDLERS[token.type];
  if (handler) return handler(token);
  return hasChildTokens(token) ? inlineTokensToText(token.tokens) : '';
}

function inlineTokensToText(tokens: Token[] | undefined): string {
  if (!tokens) return '';
  return tokens.map(inlineTokenToText).join('');
}

function formatListItem(marker: string, item: Tokens.ListItem, gap: string): string {
  const body = blockTokensToText(item.tokens, gap).trimEnd();
  const lines = body ? body.split('\n') : [''];
  const pad = ' '.repeat(marker.length + 1);
  const first = `${marker} ${lines[0]}`.trimEnd();
  const rest = lines.slice(1).map((line) => (line ? `${pad}${line}` : ''));
  return [first, ...rest].join('\n');
}

function listTokenToText(token: Tokens.List): string {
  const gap = token.loose ? '\n\n' : '\n';
  const startNum = typeof token.start === 'number' ? token.start : 1;
  return token.items
    .map((item, idx) => {
      const marker = token.ordered ? `${startNum + idx}.` : BULLET;
      return formatListItem(marker, item, gap);
    })
    .join(gap);
}

function tableCellText(cell: Tokens.TableCell): string {
  return inlineTokensToText(cell.tokens).trim();
}

function tableTokenToText(token: Tokens.Table): string {
  const header = token.header.map(tableCellText).join('\t');
  const rows = token.rows.map((row) => row.map(tableCellText).join('\t'));
  return [header, ...rows].join('\n');
}

const BLOCK_HANDLERS: Partial<Record<string, (token: Token) => string>> = {
  space: () => '',
  hr: () => '',
  code: (token) => tokenText(token).replace(/\n+$/, ''),
  list: (token) => listTokenToText(token as Tokens.List),
  table: (token) => tableTokenToText(token as Tokens.Table),
  blockquote: (token) => blockTokensToText((token as Tokens.Blockquote).tokens),
  html: (token) => inlineHtmlToText(token.raw).trim(),
};

function blockTokenToText(token: Token): string {
  const handler = BLOCK_HANDLERS[token.type];
  if (handler) return handler(token);
  return hasChildTokens(token)
    ? inlineTokensToText(token.tokens).trim()
    : String(token.raw ?? '').trim();
}

function blockTokensToText(tokens: Token[], gap = '\n\n'): string {
  return tokens.map(blockTokenToText).filter(Boolean).join(gap);
}

export function markdownToPlainText(markdown: string): string {
  const normalized = (markdown || '').replaceAll('\r\n', '\n').replaceAll('\r', '\n');
  const protectedMath = protectMathExpressions(normalized);
  const tokens = marked.lexer(protectedMath.text, { gfm: true, breaks: false });
  const plain = blockTokensToText(tokens).replace(/^\n+/, '').trimEnd();
  return restoreMathExpressions(plain, protectedMath.formulas);
}
