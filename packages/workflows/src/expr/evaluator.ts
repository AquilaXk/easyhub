import { assertNever, assertSafePropertyKey, WorkflowError } from '../ir.js';
import { MAX_EXPR_DEPTH, MAX_TEMPLATE_OUTPUT_BYTES, utf8ByteLength } from '../limits.js';
import { createEvalBudget, type EvalBudget, type ExprNode, type ExprUnaryOp } from './ast.js';
import { parseExpr } from './parser.js';

function consumeStep(budget: EvalBudget): void {
  budget.steps += 1;
  if (budget.steps > budget.maxSteps) {
    throw new WorkflowError('LIMIT_EXCEEDED', `Expression evaluation exceeded MAX_EVAL_STEPS (${budget.maxSteps})`);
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
