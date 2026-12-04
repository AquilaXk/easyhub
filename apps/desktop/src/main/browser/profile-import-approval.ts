// Approval gate for the Chrome password import, isolated from Electron so
// it can be unit-tested directly.

/** Thrown when a password import lacks the person's approval. */
export const ADMIN_APPROVAL_REQUIRED = 'Password import requires explicit approval.';

/**
 * A password import runs only with the person's explicit approval to copy the
 * saved passwords into the app's vault; otherwise it is refused. History-only
 * imports never touch the key and are always allowed. The wire field keeps its
 * name, `administratorApproved`, so paired clients stay compatible.
 */
export function requireSensitiveImportApproval(input: {
  hasSensitiveItem: boolean;
  administratorApproved: boolean;
}): void {
  if (input.hasSensitiveItem && !input.administratorApproved) throw new Error(ADMIN_APPROVAL_REQUIRED);
}
