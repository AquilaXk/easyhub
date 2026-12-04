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
  private added = new Set<string>();
  /** The first previous value of each login this dialog overwrote: undo goes back to it, not to an intermediate one. */
  private overwritten = new Map<string, Buffer>();
  private pending: PendingConflict[] = [];
  /** Bumped by `dispose`: a step that finishes after the dialog closed leaves nothing behind. */
  private generation = 0;

  constructor(private readonly options: PasswordImportSessionOptions) {}

  /** Logins that differ from the vault's and still wait for a decision. */
  get conflictCount(): number {
    return this.pending.length;
  }

  /** Whether `undo` has anything to take back. */
  get canUndo(): boolean {
    return this.added.size > 0 || this.overwritten.size > 0;
  }

  /** Adds what is new, counts what is already there, and holds back what differs. */
  async apply(source: VaultLoginSource, entries: readonly VaultImportEntry[]): Promise<PasswordImportStep> {
    const generation = this.generation;
    const outcome = await this.options.vault.mergeImportTracked(source, entries, false);
    const step = { added: outcome.added.length, unchanged: outcome.unchanged, conflicts: outcome.conflicts.length };
    if (generation !== this.generation) return step;
    for (const id of outcome.added) this.added.add(id);
    for (const entry of outcome.conflicts) {
      this.pending.push({ source, sealed: this.options.seal(JSON.stringify(entry)) });
    }
    return step;
  }

  /** Overwrites the waiting logins, or drops them; returns how many were overwritten. A source whose merge fails
   *  keeps its logins waiting, and so do the sources after it. */
  async resolveConflicts(overwrite: boolean): Promise<number> {
    const generation = this.generation;
    const pending = this.pending;
    this.pending = [];
    if (!overwrite) {
      zeroSealed(pending);
      return 0;
    }
    const sources = [...new Set(pending.map((item) => item.source))];
    let overwritten = 0;
    for (const [index, source] of sources.entries()) {
      const group = pending.filter((item) => item.source === source);
      try {
        const entries = group.map((item) => JSON.parse(this.options.unseal(item.sealed)) as VaultImportEntry);
        const outcome = await this.options.vault.mergeImportTracked(source, entries, true);
        zeroSealed(group);
        if (generation !== this.generation) {
          for (const { previous } of outcome.overwritten) previous.fill(0);
          continue;
        }
        this.record(outcome);
        overwritten += outcome.overwritten.length;
      } catch (error) {
        const unresolved = pending.filter((item) => sources.slice(index).includes(item.source));
        if (generation === this.generation) this.pending = this.pending.concat(unresolved);
        else zeroSealed(unresolved);
        throw error;
      }
    }
    return overwritten;
  }

  /** Removes what this dialog's imports added and restores what they overwrote. */
  async undo(): Promise<{ removed: number; restored: number }> {
    const overwritten = [...this.overwritten].map(([id, previous]) => ({ id, previous }));
    const result = await this.options.vault.revertImport([...this.added], overwritten);
    this.dispose();
    return result;
  }

  /** The dialog closed: nothing more can be undone or decided, and a step still running leaves nothing behind. */
  dispose(): void {
    this.generation += 1;
    zeroSealed(this.pending);
    for (const previous of this.overwritten.values()) previous.fill(0);
    this.added = new Set();
    this.overwritten = new Map();
    this.pending = [];
  }

  /** Remembers what an overwrite changed. A login this dialog added is simply removed by undo, and one it already
   *  overwrote keeps its first previous value. */
  private record(outcome: VaultImportOutcome): void {
    for (const id of outcome.added) this.added.add(id);
    for (const { id, previous } of outcome.overwritten) {
      if (this.added.has(id) || this.overwritten.has(id)) previous.fill(0);
      else this.overwritten.set(id, previous);
    }
  }
}

function zeroSealed(items: readonly PendingConflict[]): void {
  for (const { sealed } of items) sealed.fill(0);
}
