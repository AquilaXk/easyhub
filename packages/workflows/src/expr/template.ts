import { WorkflowError } from '../ir.js';
import { MAX_TEMPLATE_OUTPUT_BYTES, utf8ByteLength } from '../limits.js';
import { createEvalBudget, type EvalBudget } from './ast.js';
import { evaluateExpr } from './evaluator.js';
import { parseExpr } from './parser.js';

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
