import { assertNever, assertSafePropertyKey, WorkflowError } from './ir.js';
import {
  MAX_EVAL_STEPS,
  MAX_EXPR_BYTES,
  MAX_EXPR_DEPTH,
  MAX_EXPR_TOKENS,
  MAX_TEMPLATE_OUTPUT_BYTES,
  utf8ByteLength,
} from './limits.js';

export type ExprUnaryOp = '!' | '-';
export type ExprBinaryOp =
  | '||'
  | '&&'
  | '=='
  | '!='
  | '<'
  | '<='
  | '>'
  | '>='
  | '+'
  | '-'
  | '*'
  | '/'
  | '%';

export type ExprNode =
  | { readonly kind: 'literal'; readonly value: null | boolean | number | string }
  | { readonly kind: 'ident'; readonly name: string }
  | { readonly kind: 'member'; readonly object: ExprNode; readonly property: string }
  | { readonly kind: 'index'; readonly object: ExprNode; readonly index: ExprNode }
  | { readonly kind: 'unary'; readonly op: ExprUnaryOp; readonly operand: ExprNode }
  | { readonly kind: 'binary'; readonly op: ExprBinaryOp; readonly left: ExprNode; readonly right: ExprNode }
  | { readonly kind: 'call'; readonly callee: string; readonly args: readonly ExprNode[] };

export interface EvalBudget {
  steps: number;
  readonly maxSteps: number;
}

export function createEvalBudget(maxSteps = MAX_EVAL_STEPS): EvalBudget {
  if (!Number.isInteger(maxSteps) || maxSteps < 1 || maxSteps > MAX_EVAL_STEPS) {
    throw new WorkflowError('LIMIT_EXCEEDED', `maxSteps must be in 1..=${MAX_EVAL_STEPS}`);
  }
  return { steps: 0, maxSteps };
}

type TokenKind =
  | 'number'
  | 'string'
  | 'ident'
  | 'op'
  | 'lparen'
  | 'rparen'
  | 'lbracket'
  | 'rbracket'
  | 'dot'
  | 'comma'
  | 'eof';

interface Token {
  readonly kind: TokenKind;
  readonly value: string;
}

const BUILTIN_FUNCTIONS = new Set([
  'len',
  'lower',
  'upper',
  'trim',
  'contains',
  'startsWith',
  'endsWith',
  'min',
  'max',
]);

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
      case 39: { // '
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

class ExprParser {
  private readonly tokens: readonly Token[];
  private pos = 0;

  constructor(tokens: readonly Token[]) {
    this.tokens = tokens;
  }

  parse(): ExprNode {
    const node = this.parseOr(1);
    if (this.peek().kind !== 'eof') {
      throw new WorkflowError('EXPR_ERROR', `Unexpected trailing token "${this.peek().value}"`);
    }
    return node;
  }

  private peek(): Token {
    return this.tokens[this.pos] ?? { kind: 'eof', value: '' };
  }

  private advance(): Token {
    const tok = this.peek();
    if (this.pos < this.tokens.length) {
      this.pos += 1;
    }
    return tok;
  }

  private guardDepth(depth: number): void {
    if (depth > MAX_EXPR_DEPTH) {
      throw new WorkflowError('LIMIT_EXCEEDED', `Expression nesting exceeds MAX_EXPR_DEPTH (${MAX_EXPR_DEPTH})`);
    }
  }

  private parseOr(depth: number): ExprNode {
    this.guardDepth(depth);
    let left = this.parseAnd(depth);
    let chainDepth = depth;
    while (this.peek().kind === 'op' && this.peek().value === '||') {
      this.advance();
      chainDepth += 1;
      this.guardDepth(chainDepth);
      const right = this.parseAnd(chainDepth);
      left = { kind: 'binary', op: '||', left, right };
    }
    return left;
  }

  private parseAnd(depth: number): ExprNode {
    this.guardDepth(depth);
    let left = this.parseEquality(depth);
    let chainDepth = depth;
    while (this.peek().kind === 'op' && this.peek().value === '&&') {
      this.advance();
      chainDepth += 1;
      this.guardDepth(chainDepth);
      const right = this.parseEquality(chainDepth);
      left = { kind: 'binary', op: '&&', left, right };
    }
    return left;
  }

  private parseEquality(depth: number): ExprNode {
    this.guardDepth(depth);
    let left = this.parseComparison(depth);
    let chainDepth = depth;
    while (this.peek().kind === 'op' && (this.peek().value === '==' || this.peek().value === '!=')) {
      const op = this.advance().value as '==' | '!=';
      chainDepth += 1;
      this.guardDepth(chainDepth);
      const right = this.parseComparison(chainDepth);
      left = { kind: 'binary', op, left, right };
    }
    return left;
  }

  private parseComparison(depth: number): ExprNode {
    this.guardDepth(depth);
    let left = this.parseAdditive(depth);
    let chainDepth = depth;
    while (
      this.peek().kind === 'op' &&
      (this.peek().value === '<' ||
        this.peek().value === '<=' ||
        this.peek().value === '>' ||
        this.peek().value === '>=')
    ) {
      const op = this.advance().value as '<' | '<=' | '>' | '>=';
      chainDepth += 1;
      this.guardDepth(chainDepth);
      const right = this.parseAdditive(chainDepth);
      left = { kind: 'binary', op, left, right };
    }
    return left;
  }

  private parseAdditive(depth: number): ExprNode {
    this.guardDepth(depth);
    let left = this.parseMultiplicative(depth);
    let chainDepth = depth;
    while (this.peek().kind === 'op' && (this.peek().value === '+' || this.peek().value === '-')) {
      const op = this.advance().value as '+' | '-';
      chainDepth += 1;
      this.guardDepth(chainDepth);
      const right = this.parseMultiplicative(chainDepth);
      left = { kind: 'binary', op, left, right };
    }
    return left;
  }

  private parseMultiplicative(depth: number): ExprNode {
    this.guardDepth(depth);
    let left = this.parseUnary(depth);
    let chainDepth = depth;
    while (
      this.peek().kind === 'op' &&
      (this.peek().value === '*' || this.peek().value === '/' || this.peek().value === '%')
    ) {
      const op = this.advance().value as '*' | '/' | '%';
      chainDepth += 1;
      this.guardDepth(chainDepth);
      const right = this.parseUnary(chainDepth);
      left = { kind: 'binary', op, left, right };
    }
    return left;
  }

  private parseUnary(depth: number): ExprNode {
    this.guardDepth(depth);
    if (this.peek().kind === 'op' && (this.peek().value === '!' || this.peek().value === '-')) {
      const op = this.advance().value as ExprUnaryOp;
      const operand = this.parseUnary(depth + 1);
      return { kind: 'unary', op, operand };
    }
    return this.parsePostfix(depth);
  }

  private parsePostfix(depth: number): ExprNode {
    this.guardDepth(depth);
    let node = this.parsePrimary(depth);
    let chainDepth = depth;
    while (true) {
      if (this.peek().kind === 'dot') {
        this.advance();
        chainDepth += 1;
        this.guardDepth(chainDepth);
        const prop = this.advance();
        if (prop.kind !== 'ident') {
          throw new WorkflowError('EXPR_ERROR', 'Expected identifier after "."');
        }
        assertSafePropertyKey(prop.value, 'expression member access');
        node = { kind: 'member', object: node, property: prop.value };
        continue;
      }
      if (this.peek().kind === 'lbracket') {
        this.advance();
        chainDepth += 1;
        this.guardDepth(chainDepth);
        const index = this.parseOr(chainDepth);
        if (this.peek().kind !== 'rbracket') {
          throw new WorkflowError('EXPR_ERROR', 'Expected closing "]"');
        }
        this.advance();
        node = { kind: 'index', object: node, index };
        continue;
      }
      break;
    }
    return node;
  }

  private parsePrimary(depth: number): ExprNode {
    this.guardDepth(depth);
    const tok = this.peek();

    if (tok.kind === 'number') {
      this.advance();
      const num = Number(tok.value);
      if (!Number.isFinite(num)) {
        throw new WorkflowError('EXPR_ERROR', `Invalid numeric literal "${tok.value}"`);
      }
      return { kind: 'literal', value: num };
    }

    if (tok.kind === 'string') {
      this.advance();
      return { kind: 'literal', value: tok.value };
    }

    if (tok.kind === 'ident') {
      this.advance();
      if (tok.value === 'true') return { kind: 'literal', value: true };
      if (tok.value === 'false') return { kind: 'literal', value: false };
      if (tok.value === 'null') return { kind: 'literal', value: null };

      if (this.peek().kind === 'lparen') {
        assertSafePropertyKey(tok.value, 'expression call');
        if (!BUILTIN_FUNCTIONS.has(tok.value)) {
          throw new WorkflowError('EXPR_ERROR', `Unknown function "${tok.value}"`);
        }
        this.advance();
        const args: ExprNode[] = [];
        if (this.peek().kind !== 'rparen') {
          while (true) {
            args.push(this.parseOr(depth + 1));
            if (this.peek().kind === 'comma') {
              this.advance();
              continue;
            }
            break;
          }
        }
        if (this.peek().kind !== 'rparen') {
          throw new WorkflowError('EXPR_ERROR', `Expected ")" after arguments to ${tok.value}()`);
        }
        this.advance();
        return { kind: 'call', callee: tok.value, args };
      }

      assertSafePropertyKey(tok.value, 'expression identifier');
      return { kind: 'ident', name: tok.value };
    }

    if (tok.kind === 'lparen') {
      this.advance();
      const inner = this.parseOr(depth + 1);
      if (this.peek().kind !== 'rparen') {
        throw new WorkflowError('EXPR_ERROR', 'Expected closing ")"');
      }
      this.advance();
      return inner;
    }

    throw new WorkflowError('EXPR_ERROR', `Unexpected token "${tok.value || tok.kind}" in expression`);
  }
}

export function parseExpr(source: string): ExprNode {
  const trimmed = source.trim();
  if (trimmed.length === 0) {
    throw new WorkflowError('EXPR_ERROR', 'Expression cannot be empty');
  }
  const tokens = tokenizeExpr(trimmed);
  return new ExprParser(tokens).parse();
}

function consumeStep(budget: EvalBudget): void {
  budget.steps += 1;
  if (budget.steps > budget.maxSteps) {
    throw new WorkflowError(
      'LIMIT_EXCEEDED',
      `Expression evaluation exceeded MAX_EVAL_STEPS (${budget.maxSteps})`
    );
  }
}

function readOwnProperty(target: unknown, key: string): unknown {
  assertSafePropertyKey(key, 'property lookup');
  if (target === null || target === undefined || typeof target !== 'object') {
    return undefined;
  }
  if (Array.isArray(target)) {
    if (key === 'length') {
      return target.length;
    }
    if (/^(0|[1-9]\d*)$/.test(key)) {
      const idx = Number(key);
      if (idx >= 0 && idx < target.length && Object.hasOwn(target, idx)) {
        return target[idx];
      }
    }
    return undefined;
  }
  if (!Object.hasOwn(target, key)) {
    return undefined;
  }
  return (target as Record<string, unknown>)[key];
}

function invokeBuiltin(callee: string, args: readonly unknown[]): unknown {
  switch (callee) {
    case 'len': {
      if (args.length !== 1) throw new WorkflowError('EXPR_ERROR', 'len() requires 1 argument');
      const v = args[0];
      if (typeof v === 'string' || Array.isArray(v)) return v.length;
      if (v !== null && typeof v === 'object') return Object.keys(v).length;
      return 0;
    }
    case 'lower': {
      if (args.length !== 1 || typeof args[0] !== 'string') {
        throw new WorkflowError('EXPR_ERROR', 'lower() requires 1 string argument');
      }
      return args[0].toLowerCase();
    }
    case 'upper': {
      if (args.length !== 1 || typeof args[0] !== 'string') {
        throw new WorkflowError('EXPR_ERROR', 'upper() requires 1 string argument');
      }
      return args[0].toUpperCase();
    }
    case 'trim': {
      if (args.length !== 1 || typeof args[0] !== 'string') {
        throw new WorkflowError('EXPR_ERROR', 'trim() requires 1 string argument');
      }
      return args[0].trim();
    }
    case 'contains': {
      if (args.length !== 2) throw new WorkflowError('EXPR_ERROR', 'contains() requires 2 arguments');
      const [haystack, needle] = args;
      if (typeof haystack === 'string' && typeof needle === 'string') {
        return haystack.includes(needle);
      }
      if (Array.isArray(haystack)) {
        return haystack.includes(needle);
      }
      return false;
    }
    case 'startsWith': {
      if (args.length !== 2 || typeof args[0] !== 'string' || typeof args[1] !== 'string') {
        throw new WorkflowError('EXPR_ERROR', 'startsWith() requires 2 string arguments');
      }
      return args[0].startsWith(args[1]);
    }
    case 'endsWith': {
      if (args.length !== 2 || typeof args[0] !== 'string' || typeof args[1] !== 'string') {
        throw new WorkflowError('EXPR_ERROR', 'endsWith() requires 2 string arguments');
      }
      return args[0].endsWith(args[1]);
    }
    case 'min': {
      if (args.length !== 2 || typeof args[0] !== 'number' || typeof args[1] !== 'number') {
        throw new WorkflowError('EXPR_ERROR', 'min() requires 2 numeric arguments');
      }
      return Math.min(args[0], args[1]);
    }
    case 'max': {
      if (args.length !== 2 || typeof args[0] !== 'number' || typeof args[1] !== 'number') {
        throw new WorkflowError('EXPR_ERROR', 'max() requires 2 numeric arguments');
      }
      return Math.max(args[0], args[1]);
    }
    default:
      throw new WorkflowError('EXPR_ERROR', `Unknown function "${callee}"`);
  }
}

function evalNode(
  node: ExprNode,
  scope: Readonly<Record<string, unknown>>,
  budget: EvalBudget,
  depth: number
): unknown {
  if (depth > MAX_EXPR_DEPTH) {
    throw new WorkflowError('LIMIT_EXCEEDED', `Expression evaluation exceeds MAX_EXPR_DEPTH (${MAX_EXPR_DEPTH})`);
  }
  consumeStep(budget);

  switch (node.kind) {
    case 'literal':
      return node.value;
    case 'ident':
      return readOwnProperty(scope, node.name);
    case 'member': {
      const target = evalNode(node.object, scope, budget, depth + 1);
      return readOwnProperty(target, node.property);
    }
    case 'index': {
      const target = evalNode(node.object, scope, budget, depth + 1);
      const rawIndex = evalNode(node.index, scope, budget, depth + 1);
      if (typeof rawIndex === 'number') {
        if (!Number.isInteger(rawIndex) || rawIndex < 0) return undefined;
        return readOwnProperty(target, String(rawIndex));
      }
      if (typeof rawIndex === 'string') {
        return readOwnProperty(target, rawIndex);
      }
      return undefined;
    }
    case 'unary': {
      const val = evalNode(node.operand, scope, budget, depth + 1);
      const op: ExprUnaryOp = node.op;
      switch (op) {
        case '!':
          return !val;
        case '-':
          if (typeof val !== 'number') {
            throw new WorkflowError('EXPR_ERROR', 'Unary "-" requires a numeric operand');
          }
          return -val;
        default:
          return assertNever(op, 'unary operator');
      }
    }
    case 'binary': {
      if (node.op === '&&') {
        const left = evalNode(node.left, scope, budget, depth + 1);
        return left ? evalNode(node.right, scope, budget, depth + 1) : left;
      }
      if (node.op === '||') {
        const left = evalNode(node.left, scope, budget, depth + 1);
        return left ? left : evalNode(node.right, scope, budget, depth + 1);
      }
      const left = evalNode(node.left, scope, budget, depth + 1);
      const right = evalNode(node.right, scope, budget, depth + 1);
      switch (node.op) {
        case '==':
          return left === right;
        case '!=':
          return left !== right;
        case '<':
        case '<=':
        case '>':
        case '>=': {
          if (typeof left === 'number' && typeof right === 'number') {
            if (node.op === '<') return left < right;
            if (node.op === '<=') return left <= right;
            if (node.op === '>') return left > right;
            return left >= right;
          }
          if (typeof left === 'string' && typeof right === 'string') {
            if (node.op === '<') return left < right;
            if (node.op === '<=') return left <= right;
            if (node.op === '>') return left > right;
            return left >= right;
          }
          throw new WorkflowError('EXPR_ERROR', `Operator "${node.op}" requires matching number or string operands`);
        }
        case '+': {
          if (typeof left === 'number' && typeof right === 'number') {
            const sum = left + right;
            if (!Number.isFinite(sum)) throw new WorkflowError('EXPR_ERROR', 'Numeric overflow in "+"');
            return sum;
          }
          if (typeof left === 'string' && typeof right === 'string') {
            if (utf8ByteLength(left) + utf8ByteLength(right) > MAX_TEMPLATE_OUTPUT_BYTES) {
              throw new WorkflowError(
                'LIMIT_EXCEEDED',
                `String concatenation exceeds MAX_TEMPLATE_OUTPUT_BYTES (${MAX_TEMPLATE_OUTPUT_BYTES})`
              );
            }
            return left + right;
          }
          throw new WorkflowError('EXPR_ERROR', 'Operator "+" requires two numbers or two strings');
        }
        case '-':
        case '*':
        case '/':
        case '%': {
          if (typeof left !== 'number' || typeof right !== 'number') {
            throw new WorkflowError('EXPR_ERROR', `Operator "${node.op}" requires numeric operands`);
          }
          if ((node.op === '/' || node.op === '%') && right === 0) {
            throw new WorkflowError('EXPR_ERROR', `Division by zero in "${node.op}"`);
          }
          const out =
            node.op === '-'
              ? left - right
              : node.op === '*'
                ? left * right
                : node.op === '/'
                  ? left / right
                  : left % right;
          if (!Number.isFinite(out)) {
            throw new WorkflowError('EXPR_ERROR', `Non-finite result in "${node.op}"`);
          }
          return out;
        }
        default:
          return assertNever(node.op, 'binary operator');
      }
    }
    case 'call': {
      const evaluatedArgs: unknown[] = [];
      for (let i = 0; i < node.args.length; i += 1) {
        evaluatedArgs.push(evalNode(node.args[i], scope, budget, depth + 1));
      }
      return invokeBuiltin(node.callee, evaluatedArgs);
    }
    default:
      return assertNever(node, 'expression node');
  }
}

/**
 * Evaluates a pre-parsed (or synthetic) AST node under a hard step and depth budget.
 * Defeats shared-DAG exponential evaluation (Billion Laughs) via `budget.maxSteps`.
 */
export function evaluateExprAst(
  ast: ExprNode,
  scope: Readonly<Record<string, unknown>>,
  budget: EvalBudget = createEvalBudget()
): unknown {
  return evalNode(ast, scope, budget, 1);
}

export function evaluateExpr(
  source: string,
  scope: Readonly<Record<string, unknown>>,
  budget: EvalBudget = createEvalBudget()
): unknown {
  const ast = parseExpr(source);
  return evaluateExprAst(ast, scope, budget);
}

function stringifyTemplateValue(value: unknown): string {
  if (value === null || value === undefined) return '';
  if (typeof value === 'string') return value;
  if (typeof value === 'number' || typeof value === 'boolean') return String(value);
  try {
    return JSON.stringify(value) ?? '';
  } catch (err) {
    throw new WorkflowError(
      'EXPR_ERROR',
      `Failed to serialize template value: ${err instanceof Error ? err.message : String(err)}`
    );
  }
}

/**
 * Finds the matching `}}` outside single/double-quoted expression string literals.
 */
function findTemplateClose(template: string, start: number): number {
  let inSingle = false;
  let inDouble = false;
  for (let i = start; i < template.length; i += 1) {
    const ch = template[i];
    if (inDouble) {
      if (ch === '\\') {
        i += 1;
      } else if (ch === '"') {
        inDouble = false;
      }
      continue;
    }
    if (inSingle) {
      if (ch === '\\') {
        i += 1;
      } else if (ch === "'") {
        inSingle = false;
      }
      continue;
    }
    if (ch === '"') {
      inDouble = true;
    } else if (ch === "'") {
      inSingle = true;
    } else if (ch === '}' && template[i + 1] === '}') {
      return i;
    }
  }
  return -1;
}

/**
 * Validates every `{{ expr }}` block inside a template string without executing it.
 */
export function validateTemplate(template: string): void {
  if (utf8ByteLength(template) > MAX_TEMPLATE_OUTPUT_BYTES) {
    throw new WorkflowError(
      'LIMIT_EXCEEDED',
      `Template source exceeds MAX_TEMPLATE_OUTPUT_BYTES (${MAX_TEMPLATE_OUTPUT_BYTES})`
    );
  }
  let pos = 0;
  while (pos < template.length) {
    const open = template.indexOf('{{', pos);
    if (open === -1) break;
    const close = findTemplateClose(template, open + 2);
    if (close === -1) {
      throw new WorkflowError('EXPR_ERROR', 'Unclosed "{{" in template');
    }
    const exprText = template.slice(open + 2, close);
    parseExpr(exprText);
    pos = close + 2;
  }
}

/**
 * Renders a `{{ expr }}` template with shared step budget and strict UTF-8 output byte cap.
 */
export function renderTemplate(
  template: string,
  scope: Readonly<Record<string, unknown>>,
  budget: EvalBudget = createEvalBudget()
): string {
  if (utf8ByteLength(template) > MAX_TEMPLATE_OUTPUT_BYTES) {
    throw new WorkflowError(
      'LIMIT_EXCEEDED',
      `Template source exceeds MAX_TEMPLATE_OUTPUT_BYTES (${MAX_TEMPLATE_OUTPUT_BYTES})`
    );
  }

  let output = '';
  let outputBytes = 0;

  const appendChunk = (chunk: string): void => {
    const chunkBytes = utf8ByteLength(chunk);
    if (outputBytes + chunkBytes > MAX_TEMPLATE_OUTPUT_BYTES) {
      throw new WorkflowError(
        'LIMIT_EXCEEDED',
        `Template output exceeds MAX_TEMPLATE_OUTPUT_BYTES (${MAX_TEMPLATE_OUTPUT_BYTES})`
      );
    }
    output += chunk;
    outputBytes += chunkBytes;
  };

  let pos = 0;
  while (pos < template.length) {
    const open = template.indexOf('{{', pos);
    if (open === -1) {
      appendChunk(template.slice(pos));
      break;
    }
    if (open > pos) {
      appendChunk(template.slice(pos, open));
    }
    const close = findTemplateClose(template, open + 2);
    if (close === -1) {
      throw new WorkflowError('EXPR_ERROR', 'Unclosed "{{" in template');
    }
    const exprText = template.slice(open + 2, close);
    const val = evaluateExpr(exprText, scope, budget);
    appendChunk(stringifyTemplateValue(val));
    pos = close + 2;
  }

  return output;
}
