import { assertSafePropertyKey, WorkflowError } from '../ir.ts';
import { MAX_EXPR_DEPTH } from '../limits.ts';
import { BUILTIN_FUNCTIONS, type ExprNode, type ExprUnaryOp, type Token } from './ast.ts';
import { tokenizeExpr } from './lexer.ts';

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
