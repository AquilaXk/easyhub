import {
  assertSafePropertyKey,
  createSafeRecord,
  sanitizeValue,
  type StateNode,
  type TerminalOutcome,
  type TransitionDef,
  WorkflowError,
  type WorkflowIR,
} from './ir.js';
import { MAX_YAML_BYTES, MAX_YAML_DEPTH, MAX_YAML_NODES, utf8ByteLength } from './limits.js';
import { validateWorkflow } from './validator.js';

interface YamlLine {
  readonly lineNo: number;
  readonly indent: number;
  readonly content: string;
}

function stripInlineComment(line: string): string {
  let inSingle = false;
  let inDouble = false;
  for (let i = 0; i < line.length; i += 1) {
    const ch = line[i];
    if (inDouble) {
      if (ch === '\\') {
        i += 1;
      } else if (ch === '"') {
        inDouble = false;
      }
      continue;
    }
    if (inSingle) {
      if (ch === "'") {
        if (line[i + 1] === "'") {
          i += 1;
        } else {
          inSingle = false;
        }
      }
      continue;
    }
    if (ch === '"') {
      inDouble = true;
    } else if (ch === "'") {
      inSingle = true;
    } else if (ch === '#' && (i === 0 || line[i - 1] === ' ' || line[i - 1] === '\t')) {
      return line.slice(0, i).trimEnd();
    }
  }
  return line.trimEnd();
}

function preprocessYamlLines(source: string): YamlLine[] {
  const rawLines = source.replace(/\r\n/g, '\n').split('\n');
  const out: YamlLine[] = [];
  for (let idx = 0; idx < rawLines.length; idx += 1) {
    const raw = rawLines[idx];
    let indent = 0;
    while (indent < raw.length && raw[indent] === ' ') {
      indent += 1;
    }
    if (indent < raw.length && raw[indent] === '\t') {
      throw new WorkflowError('PARSE_ERROR', `Tab indentation is forbidden on line ${idx + 1}`);
    }
    const body = stripInlineComment(raw.slice(indent));
    if (body.length === 0 || body === '---' || body === '...') {
      continue;
    }
    out.push({ lineNo: idx + 1, indent, content: body });
  }
  return out;
}

function findUnquotedColon(text: string, allowAdjacentAfterQuote = false): number {
  let inSingle = false;
  let inDouble = false;
  let braceDepth = 0;
  let bracketDepth = 0;
  let justClosedQuote = false;
  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i];
    if (inDouble) {
      if (ch === '\\') i += 1;
      else if (ch === '"') {
        inDouble = false;
        justClosedQuote = true;
      }
      continue;
    }
    if (inSingle) {
      if (ch === "'") {
        if (text[i + 1] === "'") i += 1;
        else {
          inSingle = false;
          justClosedQuote = true;
        }
      }
      continue;
    }
    if (ch === '"') {
      inDouble = true;
      justClosedQuote = false;
    } else if (ch === "'") {
      inSingle = true;
      justClosedQuote = false;
    } else if (ch === '{') {
      braceDepth += 1;
      justClosedQuote = false;
    } else if (ch === '}') {
      braceDepth -= 1;
      justClosedQuote = false;
    } else if (ch === '[') {
      bracketDepth += 1;
      justClosedQuote = false;
    } else if (ch === ']') {
      bracketDepth -= 1;
      justClosedQuote = false;
    } else if (ch === ':' && braceDepth === 0 && bracketDepth === 0) {
      if (i + 1 === text.length || text[i + 1] === ' ' || (allowAdjacentAfterQuote && justClosedQuote)) {
        return i;
      }
      justClosedQuote = false;
    } else if (ch !== ' ') {
      justClosedQuote = false;
    }
  }
  return -1;
}

function parseQuotedString(raw: string, lineNo: number): string {
  const quote = raw[0];
  if (quote === '"') {
    if (!raw.endsWith('"') || raw.length < 2) {
      throw new WorkflowError('PARSE_ERROR', `Unterminated double-quoted string on line ${lineNo}`);
    }
    try {
      const parsed: unknown = JSON.parse(raw);
      if (typeof parsed !== 'string') {
        throw new WorkflowError('PARSE_ERROR', `Invalid quoted string on line ${lineNo}`);
      }
      return parsed;
    } catch {
      throw new WorkflowError('PARSE_ERROR', `Invalid escape sequence in string on line ${lineNo}`);
    }
  }
  if (!raw.endsWith("'") || raw.length < 2) {
    throw new WorkflowError('PARSE_ERROR', `Unterminated single-quoted string on line ${lineNo}`);
  }
  return raw.slice(1, -1).replace(/''/g, "'");
}

function rejectAnchorOrAlias(raw: string, lineNo: number): void {
  if (raw.startsWith('&') || raw.startsWith('*')) {
    throw new WorkflowError(
      'PARSE_ERROR',
      `YAML anchors and aliases are forbidden (line ${lineNo})`
    );
  }
}

function splitFlowElements(inner: string, lineNo: number): string[] {
  const parts: string[] = [];
  let current = '';
  let inSingle = false;
  let inDouble = false;
  let depth = 0;

  for (let i = 0; i < inner.length; i += 1) {
    const ch = inner[i];
    if (inDouble) {
      current += ch;
      if (ch === '\\' && i + 1 < inner.length) {
        i += 1;
        current += inner[i];
      } else if (ch === '"') {
        inDouble = false;
      }
      continue;
    }
    if (inSingle) {
      current += ch;
      if (ch === "'") {
        if (inner[i + 1] === "'") {
          i += 1;
          current += "'";
        } else {
          inSingle = false;
        }
      }
      continue;
    }
    if (ch === '"') {
      inDouble = true;
      current += ch;
    } else if (ch === "'") {
      inSingle = true;
      current += ch;
    } else if (ch === '[' || ch === '{') {
      depth += 1;
      current += ch;
    } else if (ch === ']' || ch === '}') {
      depth -= 1;
      if (depth < 0) throw new WorkflowError('PARSE_ERROR', `Unbalanced flow delimiter on line ${lineNo}`);
      current += ch;
    } else if (ch === ',' && depth === 0) {
      const piece = current.trim();
      if (piece.length === 0) {
        throw new WorkflowError('PARSE_ERROR', `Empty element in flow collection on line ${lineNo}`);
      }
      parts.push(piece);
      current = '';
    } else {
      current += ch;
    }
  }
  if (inSingle || inDouble || depth !== 0) {
    throw new WorkflowError('PARSE_ERROR', `Unclosed flow collection or string on line ${lineNo}`);
  }
  const trailing = current.trim();
  if (trailing.length > 0) {
    parts.push(trailing);
  }
  return parts;
}

class BoundedYamlParser {
  private readonly lines: readonly YamlLine[];
  private pos = 0;
  private nodes = 0;

  constructor(lines: readonly YamlLine[], initialNodes = 0) {
    this.lines = lines;
    this.nodes = initialNodes;
  }

  private bumpNode(depth: number, lineNo: number): void {
    if (depth > MAX_YAML_DEPTH) {
      throw new WorkflowError('LIMIT_EXCEEDED', `YAML nesting exceeds MAX_YAML_DEPTH (${MAX_YAML_DEPTH}) at line ${lineNo}`);
    }
    this.nodes += 1;
    if (this.nodes > MAX_YAML_NODES) {
      throw new WorkflowError('LIMIT_EXCEEDED', `YAML node count exceeds MAX_YAML_NODES (${MAX_YAML_NODES}) at line ${lineNo}`);
    }
  }

  parseDocument(): unknown {
    if (this.lines.length === 0) {
      throw new WorkflowError('PARSE_ERROR', 'Empty YAML document');
    }
    const value = this.parseBlock(this.lines[0].indent, 1);
    if (this.pos < this.lines.length) {
      throw new WorkflowError('PARSE_ERROR', `Unexpected trailing YAML content at line ${this.lines[this.pos].lineNo}`);
    }
    return value;
  }

  private parseScalarOrFlow(raw: string, depth: number, lineNo: number): unknown {
    this.bumpNode(depth, lineNo);
    const trimmed = raw.trim();
    rejectAnchorOrAlias(trimmed, lineNo);

    if (trimmed === 'null' || trimmed === '~') return null;
    if (trimmed === 'true') return true;
    if (trimmed === 'false') return false;
    if (trimmed.startsWith('"') || trimmed.startsWith("'")) {
      return parseQuotedString(trimmed, lineNo);
    }
    if (trimmed.startsWith('[')) {
      if (!trimmed.endsWith(']')) {
        throw new WorkflowError('PARSE_ERROR', `Unterminated flow sequence on line ${lineNo}`);
      }
      const inner = trimmed.slice(1, -1).trim();
      if (inner.length === 0) return [];
      return splitFlowElements(inner, lineNo).map((item) =>
        this.parseScalarOrFlow(item, depth + 1, lineNo)
      );
    }
    if (trimmed.startsWith('{')) {
      if (!trimmed.endsWith('}')) {
        throw new WorkflowError('PARSE_ERROR', `Unterminated flow mapping on line ${lineNo}`);
      }
      const inner = trimmed.slice(1, -1).trim();
      const obj = createSafeRecord<unknown>();
      if (inner.length === 0) return obj;
      for (const entry of splitFlowElements(inner, lineNo)) {
        const colon = findUnquotedColon(entry, true);
        if (colon === -1) {
          throw new WorkflowError('PARSE_ERROR', `Invalid flow mapping entry "${entry}" on line ${lineNo}`);
        }
        const rawKey = entry.slice(0, colon).trim();
        const rawVal = entry.slice(colon + 1).trim();
        const key = this.parseMappingKey(rawKey, lineNo);
        if (Object.hasOwn(obj, key)) {
          throw new WorkflowError('PARSE_ERROR', `Duplicate key "${key}" on line ${lineNo}`);
        }
        obj[key] = this.parseScalarOrFlow(rawVal, depth + 1, lineNo);
      }
      return obj;
    }
    if (/^-?(0|[1-9]\d*)(\.\d+)?$/.test(trimmed)) {
      const num = Number(trimmed);
      if (!Number.isFinite(num)) {
        throw new WorkflowError('PARSE_ERROR', `Invalid number "${trimmed}" on line ${lineNo}`);
      }
      return num;
    }
    return trimmed;
  }

  private parseMappingKey(rawKey: string, lineNo: number): string {
    rejectAnchorOrAlias(rawKey, lineNo);
    const key =
      rawKey.startsWith('"') || rawKey.startsWith("'")
        ? parseQuotedString(rawKey, lineNo)
        : rawKey;
    if (key.length === 0) {
      throw new WorkflowError('PARSE_ERROR', `Empty mapping key on line ${lineNo}`);
    }
    if (key === '<<') {
      throw new WorkflowError('PARSE_ERROR', `YAML merge keys ("<<") are forbidden (line ${lineNo})`);
    }
    assertSafePropertyKey(key, `YAML line ${lineNo}`);
    return key;
  }

  private parseBlock(expectedIndent: number, depth: number): unknown {
    const first = this.lines[this.pos];
    if (!first) {
      return null;
    }
    this.bumpNode(depth, first.lineNo);

    if (first.content === '-' || first.content.startsWith('- ')) {
      return this.parseSequence(expectedIndent, depth);
    }
    if (findUnquotedColon(first.content) !== -1) {
      return this.parseMapping(expectedIndent, depth);
    }
    this.pos += 1;
    return this.parseScalarOrFlow(first.content, depth + 1, first.lineNo);
  }

  private parseSequence(indent: number, depth: number): unknown[] {
    const items: unknown[] = [];
    while (this.pos < this.lines.length) {
      const line = this.lines[this.pos];
      if (line.indent < indent) break;
      if (line.indent > indent) {
        throw new WorkflowError('PARSE_ERROR', `Unexpected indentation at line ${line.lineNo}`);
      }
      if (line.content !== '-' && !line.content.startsWith('- ')) {
        break;
      }
      this.pos += 1;
      let afterDashOffset = 1;
      while (afterDashOffset < line.content.length && line.content[afterDashOffset] === ' ') {
        afterDashOffset += 1;
      }
      const afterDash = line.content.slice(afterDashOffset);
      const itemIndent = indent + afterDashOffset;

      if (afterDash.length === 0) {
        const next = this.lines[this.pos];
        if (!next || next.indent <= indent) {
          items.push(null);
        } else {
          items.push(this.parseBlock(next.indent, depth + 1));
        }
        continue;
      }

      if (afterDash === '-' || afterDash.startsWith('- ')) {
        // Inline nested sequence: `- - item`
        this.bumpNode(depth + 1, line.lineNo);
        const synthetic: YamlLine = { lineNo: line.lineNo, indent: itemIndent, content: afterDash };
        const nestedLines = [synthetic, ...this.lines.slice(this.pos)];
        const subParser = new BoundedYamlParser(nestedLines, this.nodes);
        const nestedValue = subParser.parseSequence(itemIndent, depth + 1);
        this.nodes = subParser.nodes;
        this.pos += subParser.pos - 1;
        items.push(nestedValue);
        continue;
      }

      const inlineColon = findUnquotedColon(afterDash);
      if (inlineColon !== -1 && !afterDash.startsWith('{') && !afterDash.startsWith('[')) {
        const obj = createSafeRecord<unknown>();
        this.bumpNode(depth + 1, line.lineNo);
        const key = this.parseMappingKey(afterDash.slice(0, inlineColon).trim(), line.lineNo);
        const rawVal = afterDash.slice(inlineColon + 1).trim();
        obj[key] = this.parseMappingValue(rawVal, itemIndent, depth + 2, line.lineNo);
        this.parseMappingEntriesInto(obj, itemIndent, depth + 1);
        items.push(obj);
      } else {
        items.push(this.parseScalarOrFlow(afterDash, depth + 1, line.lineNo));
      }
    }
    return items;
  }

  private parseMapping(indent: number, depth: number): Record<string, unknown> {
    const obj = createSafeRecord<unknown>();
    this.parseMappingEntriesInto(obj, indent, depth);
    return obj;
  }

  private parseMappingEntriesInto(
    obj: Record<string, unknown>,
    indent: number,
    depth: number
  ): void {
    while (this.pos < this.lines.length) {
      const line = this.lines[this.pos];
      if (line.indent < indent) break;
      if (line.indent > indent) {
        throw new WorkflowError('PARSE_ERROR', `Unexpected indentation at line ${line.lineNo}`);
      }
      if (line.content === '-' || line.content.startsWith('- ')) {
        break;
      }
      const colon = findUnquotedColon(line.content);
      if (colon === -1) {
        throw new WorkflowError('PARSE_ERROR', `Expected "key: value" mapping entry at line ${line.lineNo}`);
      }
      const rawKey = line.content.slice(0, colon).trim();
      const rawVal = line.content.slice(colon + 1).trim();
      const key = this.parseMappingKey(rawKey, line.lineNo);
      if (Object.hasOwn(obj, key)) {
        throw new WorkflowError('PARSE_ERROR', `Duplicate mapping key "${key}" at line ${line.lineNo}`);
      }
      this.pos += 1;
      obj[key] = this.parseMappingValue(rawVal, indent, depth + 1, line.lineNo);
    }
  }

  private parseMappingValue(
    rawVal: string,
    parentIndent: number,
    depth: number,
    lineNo: number
  ): unknown {
    if (rawVal.length > 0) {
      return this.parseScalarOrFlow(rawVal, depth, lineNo);
    }
    const next = this.lines[this.pos];
    if (!next) {
      return null;
    }
    if (next.indent === parentIndent && (next.content === '-' || next.content.startsWith('- '))) {
      return this.parseBlock(next.indent, depth);
    }
    if (next.indent <= parentIndent) {
      return null;
    }
    return this.parseBlock(next.indent, depth);
  }
}

function asRecord(value: unknown, label: string): Record<string, unknown> {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) {
    throw new WorkflowError('VALIDATION_ERROR', `${label} must be an object`);
  }
  return value as Record<string, unknown>;
}

function asString(value: unknown, label: string): string {
  if (typeof value !== 'string') {
    throw new WorkflowError('VALIDATION_ERROR', `${label} must be a string`);
  }
  return value;
}

function asOptionalString(value: unknown, label: string): string | undefined {
  if (value === undefined) return undefined;
  return asString(value, label);
}

function asOptionalNumber(value: unknown, label: string): number | undefined {
  if (value === undefined) return undefined;
  if (typeof value !== 'number' || !Number.isFinite(value)) {
    throw new WorkflowError('VALIDATION_ERROR', `${label} must be a finite number`);
  }
  return value;
}

function parseAssignRecord(value: unknown, label: string): Record<string, string> | undefined {
  if (value === undefined) return undefined;
  const rec = asRecord(value, label);
  const out = createSafeRecord<string>();
  for (const key of Object.getOwnPropertyNames(rec)) {
    assertSafePropertyKey(key, label);
    if (!Object.hasOwn(rec, key)) continue;
    out[key] = asString(rec[key], `${label}.${key}`);
  }
  return out;
}

function parseTransitionsList(value: unknown, label: string): TransitionDef[] {
  if (value === undefined) return [];
  if (!Array.isArray(value)) {
    throw new WorkflowError('VALIDATION_ERROR', `${label} must be an array`);
  }
  return value.map((item, idx) => {
    const rec = asRecord(item, `${label}[${idx}]`);
    const target = asString(rec.target, `${label}[${idx}].target`);
    const when = asOptionalString(rec.when, `${label}[${idx}].when`);
    const event = asOptionalString(rec.event, `${label}[${idx}].event`);
    const assign = parseAssignRecord(rec.assign, `${label}[${idx}].assign`);
    return { target, when, event, assign };
  });
}

function parseStateNode(id: string, raw: unknown): StateNode {
  const rec = asRecord(raw, `states.${id}`);
  const kind = asString(rec.kind, `states.${id}.kind`);
  const maxLoops = asOptionalNumber(rec.maxLoops, `states.${id}.maxLoops`);

  switch (kind) {
    case 'action': {
      const action = asString(rec.action, `states.${id}.action`);
      const params =
        rec.params !== undefined ? asRecord(rec.params, `states.${id}.params`) : undefined;
      const assign = parseAssignRecord(rec.assign, `states.${id}.assign`);
      const transitions = parseTransitionsList(rec.transitions, `states.${id}.transitions`);
      return { kind: 'action', id, action, params, assign, maxLoops, transitions };
    }
    case 'wait_event': {
      const event = asString(rec.event, `states.${id}.event`);
      const timeoutMs = asOptionalNumber(rec.timeoutMs, `states.${id}.timeoutMs`);
      const timeoutTarget = asOptionalString(rec.timeoutTarget, `states.${id}.timeoutTarget`);
      const transitions = parseTransitionsList(rec.transitions, `states.${id}.transitions`);
      return { kind: 'wait_event', id, event, timeoutMs, timeoutTarget, maxLoops, transitions };
    }
    case 'delay': {
      const durationMs = asOptionalNumber(rec.durationMs, `states.${id}.durationMs`);
      if (durationMs === undefined) {
        throw new WorkflowError('VALIDATION_ERROR', `states.${id}.durationMs is required`);
      }
      const target = asString(rec.target, `states.${id}.target`);
      return { kind: 'delay', id, durationMs, target, maxLoops };
    }
    case 'branch': {
      const transitions = parseTransitionsList(rec.transitions, `states.${id}.transitions`);
      return { kind: 'branch', id, maxLoops, transitions };
    }
    case 'terminal': {
      const outcome = asString(rec.outcome, `states.${id}.outcome`) as TerminalOutcome;
      return { kind: 'terminal', id, outcome };
    }
    default:
      throw new WorkflowError('VALIDATION_ERROR', `Unknown state kind "${kind}" in states.${id}`);
  }
}

function rawObjectToWorkflowIR(raw: unknown): WorkflowIR {
  const doc = asRecord(raw, 'workflow');
  const versionRaw = doc.version === undefined ? 1 : doc.version;
  if (versionRaw !== 1) {
    throw new WorkflowError('VALIDATION_ERROR', `Unsupported workflow version: ${String(versionRaw)}`);
  }
  const id = asString(doc.id, 'workflow.id');
  const initial = asString(doc.initial, 'workflow.initial');
  const rawStates = asRecord(doc.states, 'workflow.states');

  const states = createSafeRecord<StateNode>();
  for (const stateId of Object.getOwnPropertyNames(rawStates)) {
    assertSafePropertyKey(stateId, 'workflow.states');
    if (!Object.hasOwn(rawStates, stateId)) continue;
    states[stateId] = parseStateNode(stateId, rawStates[stateId]);
  }

  return validateWorkflow({
    version: 1,
    id,
    initial,
    states,
  });
}

function assertInputSize(source: string): void {
  const bytes = utf8ByteLength(source);
  if (bytes > MAX_YAML_BYTES) {
    throw new WorkflowError(
      'LIMIT_EXCEEDED',
      `Workflow source (${bytes} bytes) exceeds MAX_YAML_BYTES (${MAX_YAML_BYTES})`
    );
  }
}

export function parseWorkflowJson(source: string): WorkflowIR {
  assertInputSize(source);
  let parsed: unknown;
  try {
    parsed = JSON.parse(source);
  } catch (err) {
    throw new WorkflowError('PARSE_ERROR', `Invalid workflow JSON: ${err instanceof Error ? err.message : String(err)}`);
  }
  const sanitized = sanitizeValue(parsed, 'workflow JSON', MAX_YAML_DEPTH, MAX_YAML_NODES);
  return rawObjectToWorkflowIR(sanitized);
}

export function parseWorkflowYaml(source: string): WorkflowIR {
  assertInputSize(source);
  const lines = preprocessYamlLines(source);
  const parsed = new BoundedYamlParser(lines).parseDocument();
  const sanitized = sanitizeValue(parsed, 'workflow YAML', MAX_YAML_DEPTH, MAX_YAML_NODES);
  return rawObjectToWorkflowIR(sanitized);
}

export function parseWorkflow(source: string, format: 'auto' | 'json' | 'yaml' = 'auto'): WorkflowIR {
  assertInputSize(source);
  if (format === 'json') return parseWorkflowJson(source);
  if (format === 'yaml') return parseWorkflowYaml(source);
  const trimmed = source.trimStart();
  if (trimmed.startsWith('{')) {
    return parseWorkflowJson(source);
  }
  return parseWorkflowYaml(source);
}
