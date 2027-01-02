// Asks the focused conversation's composer route picker to open on its model
// pane. The listener calls preventDefault() to claim the request; the return
// value tells the caller whether anything handled it.
export const OPEN_MODEL_PICKER_EVENT = 'easyhub:open-model-picker';

export function requestOpenModelPicker(): boolean {
  if (typeof window === 'undefined' || typeof window.dispatchEvent !== 'function') return false;
  const EventCtor = window.CustomEvent ?? CustomEvent;
  return !window.dispatchEvent(new EventCtor(OPEN_MODEL_PICKER_EVENT, { cancelable: true }));
}

/** True when the composer has no model selected yet. */
export function isModelSelectionEmpty(provider: string | null | undefined, model: string | null | undefined): boolean {
  return !String(provider ?? '').trim() || !String(model ?? '').trim();
}

/** Opens the model picker directly on a single click when the composer's model
 *  field is empty. Returns true if an empty selection triggered the picker. */
export function requestOpenModelPickerOnEmpty(
  provider: string | null | undefined,
  model: string | null | undefined
): boolean {
  if (!isModelSelectionEmpty(provider, model)) return false;
  return requestOpenModelPicker();
}
