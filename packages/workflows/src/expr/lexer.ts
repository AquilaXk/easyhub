import { WorkflowError } from '../ir.js';
import { MAX_EXPR_BYTES, MAX_EXPR_TOKENS, utf8ByteLength } from '../limits.js';
import type { Token, TokenKind } from './ast.js';

function isIdentStartCode(c: number): boolean {
  return (c >= 65 && c <= 90) || (c >= 97 && c <= 122) || c === 95 || c === 36;
}

function isIdentPartCode(c: number): boolean {
  return isIdentStartCode(c) || (c >= 48 && c <= 57);
}

function isDigitCode(c: number): boolean {
  return c >= 48 && c <= 57;
}

export function tokenizeExpr(source: string): readonly Token[] {
  const byteLen = utf8ByteLength(source);
  if (byteLen > MAX_EXPR_BYTES) {
    throw new WorkflowError(
      'LIMIT_EXCEEDED',
      `Expression length (${byteLen} bytes) exceeds MAX_EXPR_BYTES (${MAX_EXPR_BYTES})`
    );
  }

  const tokens: Token[] = [];
  const pushToken = (kind: TokenKind, value: string): void => {
    tokens.push({ kind, value });
    if (tokens.length > MAX_EXPR_TOKENS) {
      throw new WorkflowError('LIMIT_EXCEEDED', `Expression exceeds MAX_EXPR_TOKENS (${MAX_EXPR_TOKENS})`);
    }
  };

  const len = source.length;
  let i = 0;
  while (i < len) {
    const code = source.charCodeAt(i);
    // Whitespace: ' ', '\t', '\r', '\n'
    if (code === 32 || code === 9 || code === 13 || code === 10) {
      i += 1;
      continue;
    }

    switch (code) {
      case 40: // (
        pushToken('lparen', '(');
        i += 1;
        continue;
      case 41: // )
        pushToken('rparen', ')');
        i += 1;
        continue;
      case 91: // [
        pushToken('lbracket', '[');
        i += 1;
        continue;
      case 93: // ]
        pushToken('rbracket', ']');
        i += 1;
        continue;
      case 46: // .
        pushToken('dot', '.');
        i += 1;
        continue;
      case 44: // ,
        pushToken('comma', ',');
        i += 1;
        continue;
      case 124: // | -> ||
        if (i + 1 < len && source.charCodeAt(i + 1) === 124) {
          pushToken('op', '||');
          i += 2;
          continue;
        }
        break;
      case 38: // & -> &&
        if (i + 1 < len && source.charCodeAt(i + 1) === 38) {
          pushToken('op', '&&');
          i += 2;
          continue;
        }
        break;
      case 61: // = -> ==
        if (i + 1 < len && source.charCodeAt(i + 1) === 61) {
          pushToken('op', '==');
          i += 2;
          continue;
        }
        break;
      case 33: // ! -> != or !
        if (i + 1 < len && source.charCodeAt(i + 1) === 61) {
          pushToken('op', '!=');
          i += 2;
        } else {
          pushToken('op', '!');
          i += 1;
        }
        continue;
      case 60: // < -> <= or <
        if (i + 1 < len && source.charCodeAt(i + 1) === 61) {
          pushToken('op', '<=');
          i += 2;
        } else {
          pushToken('op', '<');
          i += 1;
        }
        continue;
      case 62: // > -> >= or >
        if (i + 1 < len && source.charCodeAt(i + 1) === 61) {
          pushToken('op', '>=');
          i += 2;
        } else {
          pushToken('op', '>');
          i += 1;
        }
        continue;
      case 43: // +
        pushToken('op', '+');
        i += 1;
        continue;
      case 45: // -
        pushToken('op', '-');
        i += 1;
        continue;
      case 42: // *
        pushToken('op', '*');
        i += 1;
        continue;
      case 47: // /
        pushToken('op', '/');
        i += 1;
        continue;
      case 37: // %
        pushToken('op', '%');
        i += 1;
        continue;
      case 34: // "
      case 39: {
        // '
        const quote = code;
        i += 1;
        let out = '';
        let segStart = i;
        let closed = false;
        while (i < len) {
          const cur = source.charCodeAt(i);
          if (cur === 92) {
            if (i > segStart) out += source.slice(segStart, i);
            i += 1;
            if (i >= len) {
              throw new WorkflowError('EXPR_ERROR', 'Unterminated escape sequence in string literal');
            }
            const escCode = source.charCodeAt(i);
            if (escCode === 110) out += '\n';
            else if (escCode === 114) out += '\r';
            else if (escCode === 116) out += '\t';
            else if (escCode === 92) out += '\\';
            else if (escCode === 34) out += '"';
            else if (escCode === 39) out += "'";
            else {
              throw new WorkflowError('EXPR_ERROR', `Unsupported escape sequence \\${source[i]} in expression`);
            }
            i += 1;
            segStart = i;
            continue;
          }
          if (cur === quote) {
            if (i > segStart) out += source.slice(segStart, i);
            i += 1;
            closed = true;
            break;
          }
          i += 1;
        }
        if (!closed) {
          throw new WorkflowError('EXPR_ERROR', 'Unterminated string literal in expression');
        }
        pushToken('string', out);
        continue;
      }
      default:
        break;
    }

    if (isDigitCode(code)) {
      const start = i;
      i += 1;
      while (i < len && isDigitCode(source.charCodeAt(i))) i += 1;
      if (i < len && source.charCodeAt(i) === 46 && i + 1 < len && isDigitCode(source.charCodeAt(i + 1))) {
        i += 1;
        while (i < len && isDigitCode(source.charCodeAt(i))) i += 1;
      }
      pushToken('number', source.slice(start, i));
      continue;
    }

    if (isIdentStartCode(code)) {
      const start = i;
      i += 1;
      while (i < len && isIdentPartCode(source.charCodeAt(i))) i += 1;
      pushToken('ident', source.slice(start, i));
      continue;
    }

    throw new WorkflowError('EXPR_ERROR', `Unexpected character "${source[i]}" at offset ${i}`);
  }

  tokens.push({ kind: 'eof', value: '' });
  return tokens;
}
