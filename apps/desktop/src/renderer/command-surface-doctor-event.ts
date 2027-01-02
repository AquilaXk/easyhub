// Asks the app shell to open the /doctor dialog. A separate module so the
// settings bundle can raise it without pulling in the lazy dialog chunk.
export const OPEN_DOCTOR_EVENT = 'easyhub:open-doctor';

export interface OpenDoctorOptions {
  /** Keep the Settings dialog open underneath Doctor so Doctor renders as a
   *  stacked overlay above Settings. */
  overSettings?: boolean;
}

export function requestOpenDoctor(options?: OpenDoctorOptions): void {
  const EventCtor = window.CustomEvent ?? CustomEvent;
  window.dispatchEvent(new EventCtor(OPEN_DOCTOR_EVENT, options ? { detail: options } : undefined));
}
