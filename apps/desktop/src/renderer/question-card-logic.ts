import type { DesktopPromptContent, DesktopSubmitOptions } from '../shared/contract';

const utf8Encoder = new TextEncoder();

/** Pure state rules of the ask_user question card. */
export type QuestionOption = { label: string; description: string };
export type Question = {
  question: string;
  header: string;
  options: QuestionOption[];
  multi_select?: boolean;
  recommended?: number;
};
/** One question's unsent answer: picked option indexes, or a typed text. */
export type QuestionDraft = { selected: number[]; text: string };
export type QuestionAnswer = { selected: string[]; text?: string } | null;
export type QuestionPrimary = 'skip' | 'next' | 'send' | 'close';

export const emptyDraft = (): QuestionDraft => ({ selected: [], text: '' });

export function questionDraftAnswered(draft: QuestionDraft | undefined): boolean {
  return Boolean(draft && (draft.selected.length > 0 || draft.text.trim()));
}

/** Picking an option clears the typed text; a single-select pick replaces. */
export function pickOption(draft: QuestionDraft, index: number, multi: boolean): QuestionDraft {
  if (!multi) return { selected: [index], text: '' };
  const selected = draft.selected.includes(index)
    ? draft.selected.filter((value) => value !== index)
    : [...draft.selected, index].sort((a, b) => a - b);
  return { selected, text: '' };
}

/** Typing clears the picked options. */
export function typeText(draft: QuestionDraft, text: string): QuestionDraft {
  return { selected: text.trim() ? [] : draft.selected, text };
}

/** Everything the card edits. Every mutation is a pure transition of the
 *  previous state, so rapid clicks or keys can never overwrite each other. */
export type QuestionState = { drafts: QuestionDraft[]; index: number; multi: boolean[] };
export type QuestionAction =
  | { type: 'pick'; option: number }
  | { type: 'text'; value: string }
  | { type: 'go'; index: number }
  | { type: 'step'; delta: number };

export function initQuestionState(questions: Question[]): QuestionState {
  return { drafts: questions.map(emptyDraft), index: 0, multi: questions.map((q) => q.multi_select === true) };
}

export function questionReducer(state: QuestionState, action: QuestionAction): QuestionState {
  const clamp = (index: number) => Math.min(state.drafts.length - 1, Math.max(0, index));
  if (action.type === 'go') return { ...state, index: clamp(action.index) };
  if (action.type === 'step') return { ...state, index: clamp(state.index + action.delta) };
  const edit = (next: QuestionDraft) => ({
    ...state,
    drafts: state.drafts.map((draft, i) => (i === state.index ? next : draft)),
  });
  const draft = state.drafts[state.index];
  if (action.type === 'text') return edit(typeText(draft, action.value));
  return edit(pickOption(draft, action.option, state.multi[state.index]));
}

/** The one adaptive button: nothing answered skips (and closes when it is the
 *  last question with nothing answered anywhere), an answer moves on or sends. */
export function primaryAction(drafts: QuestionDraft[], index: number): QuestionPrimary {
  const last = index >= drafts.length - 1;
  if (questionDraftAnswered(drafts[index])) return last ? 'send' : 'next';
  if (!last) return 'skip';
  return drafts.some(questionDraftAnswered) ? 'send' : 'close';
}

export function buildAnswers(questions: Question[], drafts: QuestionDraft[]): QuestionAnswer[] {
  return questions.map((question, index) => {
    const draft = drafts[index];
    if (!questionDraftAnswered(draft)) return null;
    const text = draft.text.trim();
    if (text) return { selected: [], text };
    return { selected: draft.selected.map((value) => question.options[value]?.label ?? '').filter(Boolean) };
  });
}

/** The runtime's cap on a chat reply or form value. */
// WHY: Matches Rust ask_user.rs ASK_USER_MAX_TEXT cap on typed answers and form field values.
export const ASK_USER_REPLY_MAX_CHARS = 4000;

// WHY: Matches Rust ask_user.rs MAX_FORM_FIELDS cap so runaway models cannot render an unbounded form.
export const MAX_FORM_FIELDS = 16;

// WHY: Matches Rust ask_user.rs MAX_FIELD_OPTIONS cap per select/multi_select field.
export const MAX_FIELD_OPTIONS = 24;

// WHY: Matches Rust ask_user.rs MAX_FIELD_TEXT_CHARS cap on field names, labels, placeholders, and options.
export const MAX_FIELD_TEXT_CHARS = 200;

// WHY: Matches Rust ask_user.rs MAX_FORM_SERIALIZED_BYTES (16 KiB) cap so oversized forms fail closed.
export const MAX_FORM_SERIALIZED_BYTES = 16_384;

// WHY: Blocks JS Object.prototype members so form field names cannot pollute or collide with plain objects.
export const RESERVED_FIELD_NAMES: ReadonlySet<string> = new Set([
  '__proto__',
  'constructor',
  'prototype',
  'toString',
  'toLocaleString',
  'valueOf',
  'hasOwnProperty',
  'isPrototypeOf',
  'propertyIsEnumerable',
  '__defineGetter__',
  '__defineSetter__',
  '__lookupGetter__',
  '__lookupSetter__',
]);

export const FORM_FIELD_TYPES = [
  'text',
  'textarea',
  'secret',
  'number',
  'select',
  'multi_select',
  'checkbox',
  'date',
] as const;

export type FormFieldType = (typeof FORM_FIELD_TYPES)[number];

export interface FormFieldOption {
  readonly id: string;
  readonly label: string;
  readonly value: string;
}

export interface FormField {
  readonly name: string;
  readonly label: string;
  readonly type: FormFieldType;
  readonly required: boolean;
  readonly options: readonly FormFieldOption[];
  readonly placeholder?: string;
}

export type FormFieldValue = string | boolean | readonly string[];
export type FormDraft = ReadonlyMap<string, FormFieldValue>;

export type QuestionCardMode =
  | { readonly kind: 'questions'; readonly questions: readonly Question[] }
  | { readonly kind: 'fields'; readonly fields: readonly FormField[] }
  | { readonly kind: 'combined'; readonly questions: readonly Question[]; readonly fields: readonly FormField[] };

function assertNever(value: never): never {
  throw new Error(`Unexpected variant: ${String(value)}`);
}

export function isReservedFieldName(name: string): boolean {
  return RESERVED_FIELD_NAMES.has(name);
}

export function parseFormFieldType(raw: unknown): FormFieldType | null {
  if (typeof raw !== 'string') return null;
  switch (raw.trim()) {
    case 'text':
      return 'text';
    case 'textarea':
      return 'textarea';
    case 'secret':
    case 'password':
      return 'secret';
    case 'number':
      return 'number';
    case 'select':
      return 'select';
    case 'multi_select':
      return 'multi_select';
    case 'checkbox':
      return 'checkbox';
    case 'date':
      return 'date';
    default:
      return null;
  }
}

export function formFieldRequiresOptions(type: FormFieldType): boolean {
  switch (type) {
    case 'select':
    case 'multi_select':
      return true;
    case 'text':
    case 'textarea':
    case 'secret':
    case 'number':
    case 'checkbox':
    case 'date':
      return false;
    default:
      return assertNever(type);
  }
}

function parseFormOption(entry: unknown, fieldName: string, index: number): FormFieldOption | null {
  if (typeof entry === 'string') {
    const trimmed = entry.trim();
    if (!trimmed || trimmed.length > MAX_FIELD_TEXT_CHARS) return null;
    return { id: `${fieldName}-option-${index + 1}`, label: trimmed, value: trimmed };
  }
  if (!entry || typeof entry !== 'object' || Array.isArray(entry)) return null;
  const record = entry as Record<string, unknown>;
  const rawLabel = typeof record.label === 'string' ? record.label.trim() : '';
  const rawValue = typeof record.value === 'string' ? record.value.trim() : rawLabel;
  const label = rawLabel || rawValue;
  const value = rawValue || rawLabel;
  if (!label || !value || label.length > MAX_FIELD_TEXT_CHARS || value.length > MAX_FIELD_TEXT_CHARS) return null;
  const rawId = typeof record.id === 'string' ? record.id.trim() : '';
  const id = rawId && rawId.length <= MAX_FIELD_TEXT_CHARS ? rawId : `${fieldName}-option-${index + 1}`;
  return { id, label, value };
}

/** Validates optional multi-field `ask_user.fields` fail-closed (null on missing, overflow, or reserved key). */
export function approvalFields(args: unknown): FormField[] | null {
  const raw = (args as { fields?: unknown } | null)?.fields;
  if (!Array.isArray(raw) || raw.length === 0 || raw.length > MAX_FORM_FIELDS) return null;
  const seenNames = new Set<string>();
  const out: FormField[] = [];
  for (const entry of raw) {
    if (!entry || typeof entry !== 'object' || Array.isArray(entry)) return null;
    const item = entry as Record<string, unknown>;
    const name = typeof item.name === 'string' ? item.name.trim() : '';
    if (!name || name.length > MAX_FIELD_TEXT_CHARS || isReservedFieldName(name) || seenNames.has(name)) {
      return null;
    }
    seenNames.add(name);
    let label = name;
    if (item.label !== undefined && item.label !== null) {
      if (typeof item.label !== 'string') return null;
      const trimmed = item.label.trim();
      if (!trimmed || trimmed.length > MAX_FIELD_TEXT_CHARS) return null;
      label = trimmed;
    }
    let type: FormFieldType = 'text';
    if (item.type !== undefined && item.type !== null) {
      const parsed = parseFormFieldType(item.type);
      if (!parsed) return null;
      type = parsed;
    }
    if (item.required !== undefined && item.required !== null && typeof item.required !== 'boolean') {
      return null;
    }
    const required = item.required === true;
    const needsOptions = formFieldRequiresOptions(type);
    const options: FormFieldOption[] = [];
    if (item.options !== undefined && item.options !== null) {
      if (
        !needsOptions ||
        !Array.isArray(item.options) ||
        item.options.length === 0 ||
        item.options.length > MAX_FIELD_OPTIONS
      ) {
        return null;
      }
      const seenValues = new Set<string>();
      for (let i = 0; i < item.options.length; i += 1) {
        const option = parseFormOption(item.options[i], name, i);
        if (!option || seenValues.has(option.value)) return null;
        seenValues.add(option.value);
        options.push(option);
      }
    } else if (needsOptions) {
      return null;
    }
    let placeholder: string | undefined;
    if (item.placeholder !== undefined && item.placeholder !== null) {
      if (typeof item.placeholder !== 'string') return null;
      const trimmed = item.placeholder.trim();
      if (trimmed.length > MAX_FIELD_TEXT_CHARS) return null;
      if (trimmed) placeholder = trimmed;
    }
    out.push({
      name,
      label,
      type,
      required,
      options,
      ...(placeholder ? { placeholder } : {}),
    });
  }
  const serializedBytes = utf8Encoder.encode(JSON.stringify(out)).byteLength;
  if (serializedBytes > MAX_FORM_SERIALIZED_BYTES) return null;
  return out;
}

export function resolveQuestionCardMode(
  questions: readonly Question[],
  fields: readonly FormField[] | undefined
): QuestionCardMode {
  const validFields = fields && fields.length > 0 ? fields.slice(0, MAX_FORM_FIELDS) : [];
  if (questions.length > 0 && validFields.length > 0) {
    return { kind: 'combined', questions, fields: validFields };
  }
  if (validFields.length > 0) {
    return { kind: 'fields', fields: validFields };
  }
  return { kind: 'questions', questions };
}

export function initFormDraft(fields: readonly FormField[]): Map<string, FormFieldValue> {
  const draft = new Map<string, FormFieldValue>();
  for (const field of fields.slice(0, MAX_FORM_FIELDS)) {
    if (isReservedFieldName(field.name)) continue;
    switch (field.type) {
      case 'checkbox':
        draft.set(field.name, false);
        break;
      case 'multi_select':
        draft.set(field.name, []);
        break;
      case 'text':
      case 'textarea':
      case 'secret':
      case 'number':
      case 'select':
      case 'date':
        draft.set(field.name, '');
        break;
      default:
        assertNever(field.type);
    }
  }
  return draft;
}

export function isFormFieldFilled(field: FormField, value: FormFieldValue | undefined): boolean {
  switch (field.type) {
    case 'checkbox':
      return value === true;
    case 'multi_select':
      return Array.isArray(value) && value.length > 0;
    case 'number':
      return typeof value === 'string' && value.trim().length > 0 && Number.isFinite(Number(value.trim()));
    case 'text':
    case 'textarea':
    case 'secret':
    case 'select':
    case 'date':
      return typeof value === 'string' && value.trim().length > 0;
    default:
      return assertNever(field.type);
  }
}

export function missingRequiredFields(fields: readonly FormField[], draft: FormDraft): FormField[] {
  return fields.filter((field) => field.required && !isFormFieldFilled(field, draft.get(field.name)));
}

export function invalidNumberFields(fields: readonly FormField[], draft: FormDraft): FormField[] {
  return fields.filter((field) => {
    if (field.type !== 'number') return false;
    const raw = draft.get(field.name);
    if (typeof raw !== 'string') return false;
    const trimmed = raw.trim();
    return trimmed.length > 0 && !Number.isFinite(Number(trimmed));
  });
}

export function hasAnyFormValue(fields: readonly FormField[], draft: FormDraft): boolean {
  return fields.some((field) => isFormFieldFilled(field, draft.get(field.name)));
}

/** Builds a prototype-safe `editedArgs` map aligned with Rust `ask_user::format_form_answers`. */
export function buildEditedArgs(fields: readonly FormField[], draft: FormDraft): Record<string, string> {
  const out: Record<string, string> = {};
  for (const field of fields.slice(0, MAX_FORM_FIELDS)) {
    if (isReservedFieldName(field.name)) continue;
    const value = draft.get(field.name);
    let formatted = '';
    switch (field.type) {
      case 'checkbox':
        formatted = value === true ? 'true' : '';
        break;
      case 'multi_select': {
        if (Array.isArray(value) && value.length > 0) {
          const allowed = new Set(field.options.map((opt) => opt.value));
          const selected = value.filter((item) => typeof item === 'string' && allowed.has(item));
          formatted = selected.join(', ');
        }
        break;
      }
      case 'select': {
        if (typeof value === 'string') {
          const trimmed = value.trim();
          const allowed = new Set(field.options.map((opt) => opt.value));
          if (trimmed && allowed.has(trimmed)) formatted = trimmed;
        }
        break;
      }
      case 'number': {
        if (typeof value === 'string') {
          const trimmed = value.trim();
          if (trimmed && Number.isFinite(Number(trimmed))) formatted = trimmed;
        }
        break;
      }
      case 'text':
      case 'textarea':
      case 'secret':
      case 'date':
        formatted = typeof value === 'string' ? value.trim() : '';
        break;
      default:
        assertNever(field.type);
    }
    if (formatted) {
      out[field.name] = formatted.slice(0, ASK_USER_REPLY_MAX_CHARS);
    }
  }
  return out;
}

type Submit<R> = (content: DesktopPromptContent, options?: DesktopSubmitOptions) => Promise<R>;

/** Plain text (no attachments, not a slash command, within the cap) is an answer. */
function isPlainAnswer(text: string, attached: boolean): boolean {
  return Boolean(text) && text.length <= ASK_USER_REPLY_MAX_CHARS && !text.startsWith('/') && !attached;
}

/** The answer a queued follow-up stands for while a question waits, or null
 *  when it carries attachments or is a slash command. */
export function queuedPlainAnswer(entry: unknown): string | null {
  const record = (entry ?? {}) as Record<string, unknown>;
  const filled = (value: unknown) =>
    Array.isArray(value) ? value.some(Boolean) : Boolean(value && Object.values(value as object).some(Boolean));
  if (filled(record.images) || filled(record.pastedImages) || filled(record.pastedTexts)) return null;
  const text = String(record.text ?? '').trim();
  return isPlainAnswer(text, false) ? text : null;
}

/** "Steer now" on a queued follow-up while a question waits: the follow-up
 *  leaves the queue and answers the question instead of interrupting the turn
 *  (an interrupt would close the question unanswered). `answered` is false when
 *  the answer was refused; the caller then returns `text` to the composer. */
export async function steerQueuedAsAnswer(
  restore: () => Promise<string | undefined>,
  answerQuestion: (reply: string) => Promise<unknown>
): Promise<{ text: string; answered: boolean }> {
  const text = (await restore())?.trim() ?? '';
  if (!text) return { text: '', answered: false };
  try {
    return { text, answered: (await answerQuestion(text)) === true };
  } catch {
    return { text, answered: false };
  }
}

/** A message sent while a question waits. Plain text (no attachments, not a
 *  slash command) is the answer itself and is not sent again as a prompt;
 *  anything else dismisses the question, then goes out as a new request.
 *  `tooLong`: the refusal thrown for plain text over the cap instead (a
 *  handed-off session's question, whose message would reach another agent);
 *  the composer keeps the draft and shows its message. */
export function questionAwareSubmit<R>(
  submit: Submit<R>,
  answerQuestion: (reply: string) => Promise<unknown>,
  dismissQuestion: () => Promise<unknown>,
  { tooLong }: { tooLong?: (max: number) => Error } = {}
): Submit<R | boolean> {
  return async (content, options) => {
    const text = typeof content === 'string' ? content.trim() : '';
    const attached =
      Object.keys(options?.pastedImages ?? {}).length > 0 || Object.keys(options?.pastedTexts ?? {}).length > 0;
    if (tooLong && !attached && !text.startsWith('/') && text.length > ASK_USER_REPLY_MAX_CHARS) {
      throw tooLong(ASK_USER_REPLY_MAX_CHARS);
    }
    // A reply over the decision's 4000-character cap goes out whole as a
    // message instead of being cut short as an answer.
    if (isPlainAnswer(text, attached)) {
      return (await answerQuestion(text)) === true;
    }
    await dismissQuestion();
    return submit(content, options);
  };
}

/** The questions of a `kind: 'question'` approval, or null when malformed. */
export function approvalQuestions(args: unknown): Question[] | null {
  const raw = (args as { questions?: unknown } | null)?.questions;
  if (!Array.isArray(raw) || raw.length === 0) return null;
  return raw.slice(0, 4).map((entry) => {
    const item = (entry ?? {}) as Partial<Question>;
    return {
      question: String(item.question ?? ''),
      header: String(item.header ?? ''),
      options: (Array.isArray(item.options) ? item.options : []).map((option) => ({
        label: String(option?.label ?? ''),
        description: String(option?.description ?? ''),
      })),
      multi_select: item.multi_select === true,
      ...(typeof item.recommended === 'number' ? { recommended: item.recommended } : {}),
    };
  });
}
