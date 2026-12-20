import { WorkflowError } from '../ir.ts';
import { MAX_EVAL_STEPS } from '../limits.ts';

export type ExprUnaryOp = '!' | '-';
export type ExprBinaryOp = '||' | '&&' | '==' | '!=' | '<' | '<=' | '>' | '>=' | '+' | '-' | '*' | '/' | '%';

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

export type TokenKind =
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

export interface Token {
  readonly kind: TokenKind;
  readonly value: string;
}

export const BUILTIN_FUNCTIONS = new Set([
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
