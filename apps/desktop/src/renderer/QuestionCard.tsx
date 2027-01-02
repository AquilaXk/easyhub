import {
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type MutableRefObject,
} from 'react';
import { ErrorNotice } from './ErrorNotice';
import { t } from './i18n';
import { usePhoneSurfaceMarked } from './mobile-surface';
import { bindCardKeys, focusCardWhenIdle, isImeKey, isTypingTarget } from './question-card-keys';
import { getQuestionConfirm } from './question-confirm-preference';
import { readerKeyFocus } from './own-scroll-writes';
import { useSurfaceActive } from './surface-activity';
import {
  ASK_USER_REPLY_MAX_CHARS,
  buildAnswers,
  buildEditedArgs,
  emptyDraft,
  hasAnyFormValue,
  initFormDraft,
  initQuestionState,
  invalidNumberFields,
  isReservedFieldName,
  missingRequiredFields,
  primaryAction,
  type FormField,
  type FormFieldValue,
  type Question,
  type QuestionAction,
  type QuestionDraft,
  type QuestionAnswer,
  questionDraftAnswered,
  questionReducer,
  type QuestionState,
  resolveQuestionCardMode,
} from './question-card-logic';
import { useConversationReleaseHold } from './conversation-release';

export type QuestionDecision = {
  approved: boolean;
  reason?: string;
  answers?: QuestionAnswer[];
  editedArgs?: Record<string, string>;
};

const assertNever: (value: never) => never = (value) => {
  throw new Error(`Unexpected variant: ${String(value)}`);
};

function FormFieldControl({
  field,
  inputId,
  value,
  disabled,
  invalid,
  onChange,
  onBadInput,
  onCompositionChange,
  onKeyDown,
}: {
  field: FormField;
  inputId: string;
  value: FormFieldValue | undefined;
  disabled: boolean;
  invalid: boolean;
  onChange: (next: FormFieldValue) => void;
  onBadInput: (bad: boolean) => void;
  onCompositionChange: (composing: boolean) => void;
  onKeyDown: (event: ReactKeyboardEvent<HTMLElement>) => void;
}) {
  switch (field.type) {
    case 'text':
      return (
        <input
          id={inputId}
          name={field.name}
          type="text"
          className="question-form-input"
          value={typeof value === 'string' ? value : ''}
          maxLength={ASK_USER_REPLY_MAX_CHARS}
          placeholder={field.placeholder}
          required={field.required}
          aria-invalid={invalid || undefined}
          disabled={disabled}
          autoComplete="off"
          onChange={(event) => onChange(event.target.value)}
          onCompositionStart={() => onCompositionChange(true)}
          onCompositionEnd={() => onCompositionChange(false)}
          onBlur={() => onCompositionChange(false)}
          onKeyDown={onKeyDown}
        />
      );
    case 'textarea':
      return (
        <textarea
          id={inputId}
          name={field.name}
          className="question-form-textarea"
          rows={3}
          value={typeof value === 'string' ? value : ''}
          maxLength={ASK_USER_REPLY_MAX_CHARS}
          placeholder={field.placeholder}
          required={field.required}
          aria-invalid={invalid || undefined}
          disabled={disabled}
          onChange={(event) => onChange(event.target.value)}
          onCompositionStart={() => onCompositionChange(true)}
          onCompositionEnd={() => onCompositionChange(false)}
          onBlur={() => onCompositionChange(false)}
          onKeyDown={onKeyDown}
        />
      );
    case 'secret':
      return (
        <input
          id={inputId}
          name={field.name}
          type="password"
          className="question-form-input question-form-secret"
          value={typeof value === 'string' ? value : ''}
          maxLength={ASK_USER_REPLY_MAX_CHARS}
          placeholder={field.placeholder}
          required={field.required}
          aria-invalid={invalid || undefined}
          disabled={disabled}
          autoComplete="off"
          spellCheck={false}
          data-secret-input="true"
          onChange={(event) => onChange(event.target.value)}
          onCompositionStart={() => onCompositionChange(true)}
          onCompositionEnd={() => onCompositionChange(false)}
          onBlur={() => onCompositionChange(false)}
          onKeyDown={onKeyDown}
        />
      );
    case 'number':
      return (
        <input
          id={inputId}
          name={field.name}
          type="number"
          step="any"
          className="question-form-input"
          value={typeof value === 'string' ? value : ''}
          placeholder={field.placeholder}
          required={field.required}
          aria-invalid={invalid || undefined}
          disabled={disabled}
          onChange={(event) => {
            onBadInput(Boolean(event.target.validity?.badInput));
            onChange(event.target.value);
          }}
          onInput={(event) => {
            onBadInput(Boolean(event.currentTarget.validity?.badInput));
          }}
          onKeyDown={onKeyDown}
        />
      );
    case 'date':
      return (
        <input
          id={inputId}
          name={field.name}
          type="date"
          className="question-form-input"
          value={typeof value === 'string' ? value : ''}
          required={field.required}
          aria-invalid={invalid || undefined}
          disabled={disabled}
          onChange={(event) => onChange(event.target.value)}
          onKeyDown={onKeyDown}
        />
      );
    case 'select':
      return (
        <select
          id={inputId}
          name={field.name}
          className="question-form-select"
          value={typeof value === 'string' ? value : ''}
          required={field.required}
          aria-invalid={invalid || undefined}
          disabled={disabled}
          onChange={(event) => onChange(event.target.value)}
          onKeyDown={onKeyDown}
        >
          <option value="">{field.placeholder || t('Select an option')}</option>
          {field.options.map((option) => (
            <option key={option.id} value={option.value}>
              {option.label}
            </option>
          ))}
        </select>
      );
    case 'multi_select': {
      const selected = Array.isArray(value) ? value : [];
      const toggle = (optionValue: string) => {
        const next = selected.includes(optionValue)
          ? selected.filter((entry) => entry !== optionValue)
          : [...selected, optionValue];
        onChange(next);
      };
      return (
        // biome-ignore lint/a11y/useSemanticElements: styled flex group of chip buttons; a fieldset resets layout and borders
        <div
          id={inputId}
          className="question-form-multi"
          role="group"
          aria-label={field.label}
          aria-invalid={invalid || undefined}
        >
          {field.options.map((option) => {
            const checked = selected.includes(option.value);
            return (
              // biome-ignore lint/a11y/useSemanticElements: custom toggle chip button with aria-checked matches QuestionCard option chips
              <button
                key={option.id}
                type="button"
                role="checkbox"
                aria-checked={checked}
                className="question-form-chip"
                data-selected={checked || undefined}
                disabled={disabled}
                onClick={() => toggle(option.value)}
                onKeyDown={onKeyDown}
              >
                <span className="question-box" data-kind="check" aria-hidden="true">
                  {checked ? '✓' : ''}
                </span>
                <span>{option.label}</span>
              </button>
            );
          })}
        </div>
      );
    }
    case 'checkbox':
      return (
        <label className="question-form-checkbox" htmlFor={inputId}>
          <input
            id={inputId}
            name={field.name}
            type="checkbox"
            checked={value === true}
            required={field.required}
            aria-invalid={invalid || undefined}
            disabled={disabled}
            onChange={(event) => onChange(event.target.checked)}
            onKeyDown={onKeyDown}
          />
          <span>
            {field.label}
            {field.required && (
              <span className="question-form-required" aria-hidden="true">
                *
              </span>
            )}
          </span>
        </label>
      );
    default:
      return assertNever(field.type);
  }
}

function FormFieldsSection({
  fields,
  values,
  invalidNames,
  disabled,
  idPrefix,
  onFieldChange,
  onFieldBadInput,
  onCompositionChange,
  onFieldKeyDown,
}: {
  fields: readonly FormField[];
  values: ReadonlyMap<string, FormFieldValue>;
  invalidNames: ReadonlySet<string>;
  disabled: boolean;
  idPrefix: string;
  onFieldChange: (name: string, next: FormFieldValue) => void;
  onFieldBadInput: (name: string, bad: boolean) => void;
  onCompositionChange: (composing: boolean) => void;
  onFieldKeyDown: (event: ReactKeyboardEvent<HTMLElement>) => void;
}) {
  return (
    // biome-ignore lint/a11y/useSemanticElements: styled grid container; fieldset adds unwanted default border and padding
    <div className="question-form" role="group" aria-label={t('Form fields')}>
      {fields.map((field) => {
        if (isReservedFieldName(field.name)) return null;
        const inputId = `${idPrefix}-field-${field.name}`;
        const invalid = invalidNames.has(field.name);
        if (field.type === 'checkbox') {
          return (
            <div
              key={field.name}
              className="question-form-field"
              data-field-type={field.type}
              data-invalid={invalid || undefined}
            >
              <FormFieldControl
                field={field}
                inputId={inputId}
                value={values.get(field.name)}
                disabled={disabled}
                invalid={invalid}
                onChange={(next) => onFieldChange(field.name, next)}
                onBadInput={(bad) => onFieldBadInput(field.name, bad)}
                onCompositionChange={onCompositionChange}
                onKeyDown={onFieldKeyDown}
              />
            </div>
          );
        }
        return (
          <div
            key={field.name}
            className="question-form-field"
            data-field-type={field.type}
            data-invalid={invalid || undefined}
          >
            {field.type === 'multi_select' ? (
              <span className="question-form-label" id={`${inputId}-label`}>
                {field.label}
                {field.required && (
                  <span className="question-form-required" aria-hidden="true">
                    *
                  </span>
                )}
              </span>
            ) : (
              <label className="question-form-label" htmlFor={inputId}>
                {field.label}
                {field.required && (
                  <span className="question-form-required" aria-hidden="true">
                    *
                  </span>
                )}
              </label>
            )}
            <FormFieldControl
              field={field}
              inputId={inputId}
              value={values.get(field.name)}
              disabled={disabled}
              invalid={invalid}
              onChange={(next) => onFieldChange(field.name, next)}
              onBadInput={(bad) => onFieldBadInput(field.name, bad)}
              onCompositionChange={onCompositionChange}
              onKeyDown={onFieldKeyDown}
            />
          </div>
        );
      })}
    </div>
  );
}

interface CardKeyContext {
  live: MutableRefObject<{
    advance(): void;
    choose(option: number): void;
    close(): unknown;
    questions: readonly Question[];
    hasFields: boolean;
  }>;
  stateRef: MutableRefObject<QuestionState>;
  rowRefs: MutableRefObject<Array<HTMLElement | null>>;
  inputRef: MutableRefObject<HTMLInputElement | null>;
  apply(action: QuestionAction): void;
}

/** The card's keyboard shortcuts: Esc, Enter, number picks, arrows and Space. */
function routeCardKey(event: globalThis.KeyboardEvent, { live, stateRef, rowRefs, inputRef, apply }: CardKeyContext) {
  const { advance: advanceCard, choose: chooseOption, close: closeCard, questions: all, hasFields } = live.current;
  const target = event.target;
  if (isTypingTarget(target) || (target instanceof HTMLElement && target.tagName === 'SELECT')) return;
  const handled = () => {
    event.preventDefault();
    event.stopPropagation();
  };
  if (event.key === 'Escape') {
    handled();
    void closeCard();
    return;
  }
  if (all.length === 0) return;
  const { index: at, multi: multiFlags } = stateRef.current;
  const currentQuestion = all[at];
  if (!currentQuestion) return;
  // Option rows are buttons too, but Enter on them confirms the question
  // (Space or a click toggles); only other buttons keep native Enter.
  const onOption = target instanceof HTMLElement && target.classList.contains('question-option');
  const onButton = target instanceof HTMLButtonElement && !onOption;
  const onFormControl = target instanceof HTMLElement && Boolean(target.closest('.question-form'));
  if (onFormControl) return;
  const optionCount = currentQuestion.options.length;
  const multiSelect = multiFlags[at];
  const total = all.length;
  if (event.key === 'Enter') {
    if (onButton || (hasFields && at >= total - 1)) return;
    handled();
    advanceCard();
  } else if (/^[1-9]$/.test(event.key)) {
    const number = Number(event.key);
    if (number <= optionCount) {
      handled();
      chooseOption(number - 1);
    } else if (number === optionCount + 1) {
      handled();
      readerKeyFocus(inputRef.current);
    }
  } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
    handled();
    const active = rowRefs.current.indexOf(document.activeElement as HTMLElement | null);
    const step = event.key === 'ArrowDown' ? 1 : -1;
    const entry = step > 0 ? 0 : optionCount;
    const next = active < 0 ? entry : Math.min(optionCount, Math.max(0, active + step));
    readerKeyFocus(rowRefs.current[next]);
  } else if (event.key === ' ' && multiSelect && !onButton) {
    const active = rowRefs.current.indexOf(document.activeElement as HTMLElement | null);
    if (active >= 0 && active < optionCount) {
      handled();
      apply({ type: 'pick', option: active });
    }
  } else if ((event.key === 'ArrowLeft' || event.key === 'ArrowRight') && total > 1) {
    handled();
    apply({ type: 'step', delta: event.key === 'ArrowRight' ? 1 : -1 });
  }
}

/** The pending ask_user question or structured multi-field form, shown in the transcript where its call sits. */
export function QuestionCard({
  questions = [],
  fields,
  resolve,
  draftsRef,
  formDraftRef,
  agentMode = false,
}: {
  questions?: Question[];
  /** Optional structured form fields (up to MAX_FORM_FIELDS = 16). */
  fields?: readonly FormField[];
  /** Agent mode: the card narrows to the bubble column (question-card-keys.ts). */
  agentMode?: boolean;
  /** Kept current with the card's drafts so the composer can send them along with a reply. */
  draftsRef?: MutableRefObject<QuestionDraft[]>;
  /** Kept current with the card's structured form values. */
  formDraftRef?: MutableRefObject<Map<string, FormFieldValue> | null>;
  /** true/false: recorded or refused (another device answered first; the card
   *  stays disabled until the approval leaves the snapshot). */
  resolve: (decision: QuestionDecision) => Promise<unknown>;
}) {
  const idPrefix = useId();
  const mode = resolveQuestionCardMode(questions, fields);
  const activeFields = mode.kind === 'questions' ? [] : mode.fields;
  const hasFields = activeFields.length > 0;
  // A remounted card (its row moved, the list re-keyed) resumes from the
  // parent's drafts, which belong to this approval alone.
  const [state, setState] = useState<QuestionState>(() => {
    const fresh = initQuestionState(questions);
    const kept = draftsRef?.current;
    return kept?.length === fresh.drafts.length ? { ...fresh, drafts: kept } : fresh;
  });
  const [formValues, setFormValues] = useState<Map<string, FormFieldValue>>(() => {
    const kept = formDraftRef?.current;
    return kept && kept.size > 0 ? new Map(kept) : initFormDraft(activeFields);
  });
  const [invalidFieldNames, setInvalidFieldNames] = useState<ReadonlySet<string>>(() => new Set());
  // Tracks Chromium <input type="number"> badInput state, where event.target.value stays "" on non-numeric text.
  const [badNumberNames, setBadNumberNames] = useState<ReadonlySet<string>>(() => new Set());
  const badNumberNamesRef = useRef<ReadonlySet<string>>(badNumberNames);
  badNumberNamesRef.current = badNumberNames;
  const updateFieldBadInput = useCallback((name: string, bad: boolean) => {
    const current = badNumberNamesRef.current;
    if (bad === current.has(name)) return;
    const next = new Set(current);
    if (bad) next.add(name);
    else next.delete(name);
    badNumberNamesRef.current = next;
    setBadNumberNames(next);
  }, []);
  // The ref is advanced with the same transition as the state, so a second
  // click or key before React re-renders still builds on the first one.
  const stateRef = useRef(state);
  const formValuesRef = useRef(formValues);
  formValuesRef.current = formValues;
  // Enter / ← are keyboard hints; a touch-only phone has the buttons instead.
  const phone = usePhoneSurfaceMarked();
  if (draftsRef) draftsRef.current = stateRef.current.drafts;
  if (formDraftRef) formDraftRef.current = formValuesRef.current;
  // Picks or typed/form answers not sent yet keep the conversation: every card
  // answers for itself, a handed-off session's card included.
  useConversationReleaseHold(
    () =>
      stateRef.current.drafts.some(questionDraftAnswered) ||
      (hasFields && hasAnyFormValue(activeFields, formValuesRef.current))
  );
  const apply = useCallback(
    (action: QuestionAction) => {
      stateRef.current = questionReducer(stateRef.current, action);
      if (draftsRef) draftsRef.current = stateRef.current.drafts;
      setState(stateRef.current);
    },
    [draftsRef]
  );
  const updateFormField = useCallback(
    (name: string, next: FormFieldValue) => {
      if (isReservedFieldName(name)) return;
      const updated = new Map(formValuesRef.current);
      updated.set(name, next);
      formValuesRef.current = updated;
      if (formDraftRef) formDraftRef.current = updated;
      setFormValues(updated);
      setInvalidFieldNames((current) => {
        if (!current.has(name)) return current;
        const copy = new Set(current);
        copy.delete(name);
        return copy;
      });
    },
    [formDraftRef]
  );
  const { drafts, index } = state;
  const [resolving, setResolving] = useState(false);
  const [error, setError] = useState('');
  const resolvingRef = useRef(false);
  const composingRef = useRef(false);
  const cardRef = useRef<HTMLElement | null>(null);
  const rowRefs = useRef<Array<HTMLElement | null>>([]);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const question = questions[index];
  const draft = drafts[index] ?? emptyDraft();
  const multi = question?.multi_select === true;
  const total = questions.length;
  const showFormNow = hasFields && (mode.kind === 'fields' || index >= total - 1);

  const decide = useCallback(
    async (decision: QuestionDecision) => {
      if (resolvingRef.current) return;
      resolvingRef.current = true;
      setError('');
      setResolving(true);
      try {
        const accepted = await resolve(decision);
        if (accepted === 'unconfirmed') {
          resolvingRef.current = false;
          setResolving(false);
          return;
        }
        if (typeof accepted === 'boolean') return;
        setError(t('This decision could not be saved. Please try again.'));
      } catch (reason) {
        const detail = reason instanceof Error ? reason.message : String(reason || '');
        setError(
          detail
            ? t('This decision could not be saved: {{detail}}', { detail })
            : t('This decision could not be saved. Please try again.')
        );
      }
      resolvingRef.current = false;
      setResolving(false);
    },
    [resolve]
  );
  const close = useCallback(() => decide({ approved: false, reason: 'dismissed by user' }), [decide]);

  const validateAndSubmitForm = useCallback(
    (answers?: QuestionAnswer[]) => {
      const domBadNumbers = new Set<string>(badNumberNamesRef.current);
      if (cardRef.current) {
        for (const input of cardRef.current.querySelectorAll<HTMLInputElement>('.question-form input[type="number"]')) {
          if (input.name && input.validity?.badInput) domBadNumbers.add(input.name);
        }
      }
      const badNumbers = activeFields.filter(
        (field) =>
          field.type === 'number' &&
          (domBadNumbers.has(field.name) || invalidNumberFields([field], formValuesRef.current).length > 0)
      );
      if (badNumbers.length > 0) {
        setInvalidFieldNames(new Set(badNumbers.map((field) => field.name)));
        setError(
          t('Please enter a valid number for: {{fields}}', {
            fields: badNumbers.map((field) => field.label).join(', '),
          })
        );
        return;
      }
      const missing = missingRequiredFields(activeFields, formValuesRef.current);
      if (missing.length > 0) {
        setInvalidFieldNames(new Set(missing.map((field) => field.name)));
        setError(
          t('Please fill in required fields: {{fields}}', {
            fields: missing.map((field) => field.label).join(', '),
          })
        );
        return;
      }
      setInvalidFieldNames(new Set());
      const editedArgs = buildEditedArgs(activeFields, formValuesRef.current);
      const hasEdited = Object.keys(editedArgs).length > 0;
      const hasQuestionAnswers = Boolean(answers && answers.some(Boolean));
      if (!hasEdited && !hasQuestionAnswers) {
        void close();
        return;
      }
      void decide({
        approved: true,
        ...(answers ? { answers } : {}),
        ...(hasEdited ? { editedArgs } : {}),
      });
    },
    [activeFields, close, decide]
  );

  const advance = () => {
    switch (mode.kind) {
      case 'questions': {
        const { drafts: current, index: at } = stateRef.current;
        const action = primaryAction(current, at);
        if (action === 'close') return void close();
        if (action === 'send') return void decide({ approved: true, answers: buildAnswers(questions, current) });
        apply({ type: 'step', delta: 1 });
        return;
      }
      case 'fields': {
        validateAndSubmitForm();
        return;
      }
      case 'combined': {
        const { drafts: current, index: at } = stateRef.current;
        if (at < questions.length - 1) {
          apply({ type: 'step', delta: 1 });
          return;
        }
        validateAndSubmitForm(buildAnswers(questions, current));
        return;
      }
      default:
        assertNever(mode);
    }
  };
  // A single-select pick with no typed text is the whole answer: move on,
  // unless this device asks for an explicit Next/Send first or the card carries form fields.
  const choose = (option: number) => {
    apply({ type: 'pick', option });
    if (getQuestionConfirm() || showFormNow) return;
    const { drafts: current, index: at, multi: multiFlags } = stateRef.current;
    const draftNow = current[at];
    if (!multiFlags[at] && !draftNow.text.trim() && draftNow.selected.includes(option)) advance();
  };

  const live = useRef({ advance, choose, close, questions, hasFields });
  live.current = { advance, choose, close, questions, hasFields };
  const focusRow = (row: number) => readerKeyFocus(rowRefs.current[row]);
  // The card takes focus when nothing else holds it, so the shortcuts work at
  // once; a user already typing in the composer keeps typing there (sending
  // from it closes the question).
  useEffect(() => {
    if (cardRef.current) focusCardWhenIdle(cardRef.current);
  }, []);
  // A card in a retained or parked conversation answers no key: it would
  // otherwise outrank the shown conversation's card in the same pane.
  const surfaceActive = useSurfaceActive();
  useEffect(() => {
    const card = cardRef.current;
    if (!card || !surfaceActive) return;
    return bindCardKeys(card, (event) => routeCardKey(event, { live, stateRef, rowRefs, inputRef, apply }));
  }, [apply, surfaceActive]);

  const moveFromInput = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (composingRef.current || isImeKey(event.nativeEvent)) return;
    const optionCount = question?.options.length ?? 0;
    if (event.key === 'Enter') {
      event.preventDefault();
      advance();
    } else if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      void close();
    } else if (event.key === 'ArrowUp' && optionCount > 0) {
      event.preventDefault();
      focusRow(optionCount - 1);
    }
  };

  const handleFormKeyDown = (event: ReactKeyboardEvent<HTMLElement>) => {
    if (composingRef.current || isImeKey(event.nativeEvent)) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      void close();
    }
  };

  const typed = draft.text.trim().length > 0;
  const formHasValues = hasFields && (hasAnyFormValue(activeFields, formValues) || badNumberNames.size > 0);
  const formHasRequired = hasFields && activeFields.some((field) => field.required);
  let primary: 'skip' | 'next' | 'send' | 'close';
  switch (mode.kind) {
    case 'questions':
      primary = primaryAction(drafts, index);
      break;
    case 'fields':
      primary = formHasValues || formHasRequired ? 'send' : 'close';
      break;
    case 'combined': {
      const base = primaryAction(drafts, index);
      primary = index >= total - 1 && (formHasValues || formHasRequired) ? 'send' : base;
      break;
    }
    default:
      assertNever(mode);
  }
  const primaryLabel = {
    skip: t('Skip'),
    next: t('Next'),
    send: t('Send'),
    close: t('Close'),
  }[primary];
  const headerTitle = mode.kind === 'fields' ? t('Additional details') : question?.header || t('Question');
  const meta =
    mode.kind === 'fields'
      ? t('{{count}} fields', { count: activeFields.length })
      : [
          total > 1 ? `${index + 1}/${total}` : '',
          multi ? t('Multiple') : '',
          hasFields ? t('{{count}} fields', { count: activeFields.length }) : '',
        ]
          .filter(Boolean)
          .join(' · ');
  const hint =
    mode.kind === 'fields'
      ? [formHasRequired ? t('Fields marked * are required') : '', phone ? '' : `Ctrl+Enter ${primaryLabel}`]
          .filter(Boolean)
          .join(' · ')
      : [
          draft.selected.length > 0 ? t('{{count}} selected', { count: draft.selected.length }) : '',
          phone ? '' : showFormNow ? `Ctrl+Enter ${primaryLabel}` : `Enter ${primaryLabel}`,
          !phone && index > 0 ? `← ${t('Previous question')}` : '',
        ]
          .filter(Boolean)
          .join(' · ');

  const handleCardKeyDown = (event: ReactKeyboardEvent<HTMLElement>) => {
    if (!showFormNow || composingRef.current || isImeKey(event.nativeEvent)) return;
    if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      advance();
    }
  };

  return (
    // biome-ignore lint/a11y/useSemanticElements: an <article> must keep its tag; role="group" names the question region
    <article
      ref={cardRef}
      tabIndex={-1}
      className="question-card"
      role="group"
      aria-label={t('Agent question')}
      data-multi={multi || undefined}
      data-has-fields={hasFields || undefined}
      data-agent-mode={agentMode || undefined}
      onKeyDown={handleCardKeyDown}
    >
      <div className="question-head">
        <span className="question-icon" aria-hidden="true">
          ?
        </span>
        <span className="question-title">
          <strong>{headerTitle}</strong>
          {meta && <span className="question-meta">{meta}</span>}
        </span>
        <button type="button" className="question-close" aria-label={t('Close question')} onClick={() => void close()}>
          ✕
        </button>
      </div>
      {question && (
        <>
          <div className="question-text">{question.question}</div>
          {/* biome-ignore lint/a11y/useAriaPropsSupportedByRole: the role is group or radiogroup, both of which take aria-label */}
          <div className="question-options" role={multi ? 'group' : 'radiogroup'} aria-label={t('Options')}>
            {question.options.map((option, i) => {
              const on = draft.selected.includes(i);
              return (
                // biome-ignore lint/a11y/useAriaPropsSupportedByRole: the role is checkbox or radio, both of which take aria-checked
                <button
                  // biome-ignore lint/suspicious/noArrayIndexKey: options are positional and never reorder
                  key={i}
                  ref={(node) => {
                    rowRefs.current[i] = node;
                  }}
                  type="button"
                  className="question-option"
                  role={multi ? 'checkbox' : 'radio'}
                  aria-checked={on}
                  data-selected={on || undefined}
                  disabled={resolving}
                  onClick={() => choose(i)}
                >
                  <span className="question-box" data-kind={multi ? 'check' : 'radio'} aria-hidden="true">
                    {multi && on ? '✓' : ''}
                  </span>
                  <span className="question-option-text">
                    <span className="question-option-label">
                      {option.label}
                      {question.recommended === i && <span className="question-rec">{t('Recommended')}</span>}
                    </span>
                    {option.description && <span className="question-option-desc">{option.description}</span>}
                  </span>
                  {i < 9 && <span className="question-key">{i + 1}</span>}
                </button>
              );
            })}
          </div>
          <label className="question-other" data-typed={typed || undefined}>
            <input
              ref={(node) => {
                inputRef.current = node;
                rowRefs.current[question.options.length] = node;
              }}
              type="text"
              value={draft.text}
              maxLength={ASK_USER_REPLY_MAX_CHARS}
              disabled={resolving}
              placeholder={t('Type your own answer')}
              aria-label={t('Type your own answer')}
              autoComplete="off"
              spellCheck={false}
              onChange={(event) =>
                apply({ type: 'text', value: event.target.value.slice(0, ASK_USER_REPLY_MAX_CHARS) })
              }
              onCompositionStart={() => {
                composingRef.current = true;
              }}
              onCompositionEnd={() => {
                composingRef.current = false;
              }}
              onBlur={() => {
                composingRef.current = false;
              }}
              onKeyDown={moveFromInput}
            />
          </label>
          {draft.text.length >= ASK_USER_REPLY_MAX_CHARS && (
            <small className="question-truncation-notice" data-truncation-notice="true" role="status">
              {t('Truncated at {{max}} characters', { max: ASK_USER_REPLY_MAX_CHARS })}
            </small>
          )}
        </>
      )}
      {showFormNow && (
        <FormFieldsSection
          fields={activeFields}
          values={formValues}
          invalidNames={invalidFieldNames}
          disabled={resolving}
          idPrefix={idPrefix}
          onFieldChange={updateFormField}
          onFieldBadInput={updateFieldBadInput}
          onCompositionChange={(composing) => {
            composingRef.current = composing;
          }}
          onFieldKeyDown={handleFormKeyDown}
        />
      )}
      {error && <ErrorNotice summary={error} />}
      <div className="question-foot">
        <span className="question-hint">{hint}</span>
        {index > 0 && (
          <button
            type="button"
            className="turn-changes-action question-btn"
            data-action="previous"
            disabled={resolving}
            onClick={() => apply({ type: 'step', delta: -1 })}
          >
            {t('Previous')}
          </button>
        )}
        <button
          type="button"
          className={`${primary === 'send' || primary === 'next' ? 'turn-changes-view' : 'turn-changes-action'} question-btn`}
          data-primary
          data-action={primary}
          disabled={resolving}
          onClick={advance}
        >
          {primaryLabel}
        </button>
      </div>
    </article>
  );
}
