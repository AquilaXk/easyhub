// IME composition lifecycle for the composer textarea. Chromium does not
// report `KeyboardEvent.isComposing` consistently across every IME event
// ordering (especially Korean Hangul IMEs), so explicit composition events,
// keyCode 229, and Process key states are tracked together without clobbering
// caret position during composition.
import { useEffect, useRef, type Dispatch, type MutableRefObject, type RefObject, type SetStateAction } from 'react';
import { isMobileRemoteSurface } from './mobile-surface';

const composingElements = new WeakSet<Element>();

/** Window (ms) after compositionend where a trailing synthetic Enter/229 keydown
 *  from Korean/CJK IMEs must not prematurely submit or jump history. */
export const IME_POST_COMPOSITION_GUARD_MS = 32;

/** True while an IME composition is open in this composer textarea. */
export function isComposerComposing(element: Element): boolean {
  return composingElements.has(element);
}

/** True when a keyboard event belongs to an active IME composition (Korean Hangul, CJK, etc.). */
export function isImeComposingEvent(
  event: Pick<KeyboardEvent, 'isComposing' | 'keyCode' | 'key'>,
  composingRef: { current: boolean }
): boolean {
  return composingRef.current || Boolean(event.isComposing) || event.keyCode === 229 || event.key === 'Process';
}

/** Commits the IME composition still open in the focused field before a send
 *  empties it. A programmatic value change drops the composition without
 *  `compositionend` and without telling the keyboard, which then writes its
 *  composing text back into the emptied field. A focus change is the one
 *  page-side way to end it: the browser commits the text, and on Android the
 *  keyboard's input session restarts, so the span is dropped. */
export function finishComposerComposition(element: HTMLTextAreaElement | null): void {
  if (!element || document.activeElement !== element || !composingElements.has(element)) return;
  element.blur();
  element.focus({ preventScroll: true });
}

/** A line break asked for while a composition is open waits for the commit;
 *  once written, that key press breaks no further line until its keyup. */
export interface ComposerImeNewline {
  pending: (() => void) | null;
  done: boolean;
}

export function useComposerIme({
  textarea,
  composingRef,
  suppressImeLineBreakRef,
  draftRef,
  setDraft,
  setCaretOffset,
}: {
  textarea: RefObject<HTMLTextAreaElement | null>;
  composingRef: MutableRefObject<boolean>;
  suppressImeLineBreakRef: MutableRefObject<boolean>;
  draftRef: MutableRefObject<string>;
  setDraft: Dispatch<SetStateAction<string>>;
  setCaretOffset: (offset: number) => void;
}): RefObject<ComposerImeNewline> {
  const newlineRef = useRef<ComposerImeNewline>({ pending: null, done: false });
  useEffect(() => {
    const element = textarea.current;
    if (!element) return undefined;
    let reconcileFrame = 0;
    const onCompositionStart = () => {
      window.cancelAnimationFrame?.(reconcileFrame);
      composingRef.current = true;
      composingElements.add(element);
    };
    const onCompositionUpdate = () => {
      composingRef.current = true;
      composingElements.add(element);
    };
    const onBlur = () => {
      window.cancelAnimationFrame?.(reconcileFrame);
      composingRef.current = false;
      composingElements.delete(element);
      newlineRef.current = { pending: null, done: false };
    };
    const onKeyUp = (event: KeyboardEvent) => {
      if (event.code === 'Enter' || event.code === 'NumpadEnter') newlineRef.current.done = false;
    };
    const onCompositionEnd = () => {
      composingRef.current = false;
      composingElements.delete(element);
      const committed = element.value;
      const caret = element.selectionStart;
      if (draftRef.current !== committed) {
        draftRef.current = committed;
        setDraft((current) => (current === committed ? current : committed));
      }
      if (typeof caret === 'number') setCaretOffset(caret);
      const newline = newlineRef.current.pending;
      if (newline) {
        newlineRef.current = { pending: null, done: true };
        newline();
      }
      window.cancelAnimationFrame?.(reconcileFrame);
      if (typeof window.requestAnimationFrame === 'function') {
        reconcileFrame = window.requestAnimationFrame(() => {
          // Never overwrite value or caret if a new Korean syllable started composing in the next frame.
          if (composingRef.current || composingElements.has(element) || textarea.current !== element) return;
          const value = element.value;
          if (draftRef.current !== value) {
            draftRef.current = value;
            setDraft((current) => (current === value ? current : value));
          }
          if (typeof element.selectionStart === 'number') setCaretOffset(element.selectionStart);
        });
      }
    };
    const onBeforeInput = (event: InputEvent) => {
      // A composing Enter commits the IME candidate; it is not a request for a
      // line break. Electron can deliver the follow-up newline after
      // compositionend and a later task, using either browser input type.
      // Phone keyboards are exempt: their Enter is the line-break key.
      const newline = event.inputType === 'insertLineBreak' || event.inputType === 'insertParagraph';
      if (
        newline &&
        !isMobileRemoteSurface() &&
        (composingRef.current || event.isComposing || suppressImeLineBreakRef.current)
      ) {
        event.preventDefault();
        suppressImeLineBreakRef.current = false;
      }
    };
    element.addEventListener('compositionstart', onCompositionStart);
    element.addEventListener('compositionupdate', onCompositionUpdate);
    element.addEventListener('compositionend', onCompositionEnd);
    element.addEventListener('beforeinput', onBeforeInput);
    element.addEventListener('blur', onBlur);
    element.addEventListener('keyup', onKeyUp);
    return () => {
      composingElements.delete(element);
      element.removeEventListener('blur', onBlur);
      element.removeEventListener('keyup', onKeyUp);
      window.cancelAnimationFrame?.(reconcileFrame);
      element.removeEventListener('compositionstart', onCompositionStart);
      element.removeEventListener('compositionupdate', onCompositionUpdate);
      element.removeEventListener('compositionend', onCompositionEnd);
      element.removeEventListener('beforeinput', onBeforeInput);
    };
  }, [composingRef, draftRef, setCaretOffset, setDraft, suppressImeLineBreakRef, textarea]);
  return newlineRef;
}
