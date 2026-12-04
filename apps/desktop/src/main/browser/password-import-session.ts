// One open Import dialog's password imports: what each step added, which logins differ from the vault and wait for
// a decision, and what is needed to undo it all. The state lives in memory only and only while the dialog is open.
// Nothing here keeps a plaintext password: a login that waits for a decision and the values an overwrite replaced
// are held sealed the way the vault seals its file.
import type { CredentialVault, VaultImportEntry, VaultImportOutcome, VaultLoginSource } from './credential-vault';

type Vault = Pick<CredentialVault, 'mergeImportTracked' | 'revertImport'>;

export interface PasswordImportStep {
  added: number;
  /** Already in the vault with the same password. */
  unchanged: number;
  /** Differ from the vault's password for the same site and username; they wait for `resolveConflicts`. */
  conflicts: number;
}

interface PendingConflict {
  source: VaultLoginSource;
  sealed: Buffer;
}

export interface PasswordImportSessionOptions {
  vault: Vault;
  seal: (plaintext: string) => Buffer;
  unseal: (sealed: Buffer) => string;
}

export class PasswordImportSession {
  private added: string[] = [];
  private overwritten: VaultImportOutcome['overwritten'] = [];
  private pending: PendingConflict[] = [];

  constructor(private readonly options: PasswordImportSessionOptions) {}

  /** Logins that differ from the vault's and still wait for a decision. */
  get conflictCount(): number {
    return this.pending.length;
  }

  /** Whether `undo` has anything to take back. */
  get canUndo(): boolean {
    return this.added.length > 0 || this.overwritten.length > 0;
  }

  /** Adds what is new, counts what is already there, and holds back what differs. */
  async apply(source: VaultLoginSource, entries: readonly VaultImportEntry[]): Promise<PasswordImportStep> {
    const outcome = await this.options.vault.mergeImportTracked(source, entries, false);
    this.added.push(...outcome.added);
    for (const entry of outcome.conflicts) {
      this.pending.push({ source, sealed: this.options.seal(JSON.stringify(entry)) });
    }
    return { added: outcome.added.length, unchanged: outcome.unchanged, conflicts: outcome.conflicts.length };
  }

  /** Overwrites the waiting logins, or drops them; returns how many were overwritten. */
  async resolveConflicts(overwrite: boolean): Promise<number> {
    const pending = this.pending;
    this.pending = [];
    if (!overwrite) {
      for (const { sealed } of pending) sealed.fill(0);
      return 0;
    }
    let overwritten = 0;
    for (const source of new Set(pending.map((item) => item.source))) {
      const entries = pending
        .filter((item) => item.source === source)
        .map((item) => JSON.parse(this.options.unseal(item.sealed)) as VaultImportEntry);
      const outcome = await this.options.vault.mergeImportTracked(source, entries, true);
      this.added.push(...outcome.added);
      this.overwritten.push(...outcome.overwritten);
      overwritten += outcome.overwritten.length;
    }
    for (const { sealed } of pending) sealed.fill(0);
    return overwritten;
  }

  /** Removes what this dialog's imports added and restores what they overwrote. */
  async undo(): Promise<{ removed: number; restored: number }> {
    const result = await this.options.vault.revertImport(this.added, this.overwritten);
    this.dispose();
    return result;
  }

  /** The dialog closed: nothing more can be undone or decided. */
  dispose(): void {
    for (const { sealed } of this.pending) sealed.fill(0);
    for (const { previous } of this.overwritten) previous.fill(0);
    this.added = [];
    this.overwritten = [];
    this.pending = [];
  }
}
