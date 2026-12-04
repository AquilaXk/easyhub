// The guided half of the password import. Chrome 127+ binds most saved passwords to its own process, so the direct
// read leaves them and the person exports them from Chrome. This flow opens Chrome on the export page, watches the
// Downloads folder for the file (or takes one the person picks or drops), imports it, asks once about logins whose
// password differs, deletes the plaintext file when asked, and can undo the import while the dialog is open.
// The renderer never names a path: it holds an opaque token for a file this process already checked.
import type {
  DesktopBrowserPasswordImportCommand,
  DesktopBrowserPasswordImportResults,
} from '../../shared/contract-browser';
import { CHROME_EXPORT_URL, openChromeExport } from './chrome-export-launch';
import type { CredentialVault } from './credential-vault';
import { decodePasswordCsv, parsePasswordCsv } from './password-csv';
import {
  deletePasswordCsvFile,
  inspectPasswordCsvFile,
  isUnsafeWindowsPath,
  PasswordCsvFileError,
  type PasswordCsvFileInfo,
  readPasswordCsvFile,
} from './password-csv-file';
import { PasswordCsvGuide, type PasswordCsvGuideOptions } from './password-csv-guide';
import { PasswordImportSession } from './password-import-session';
import { isSyncedFolder } from './synced-folder';

type Command = DesktopBrowserPasswordImportCommand;
type Results = DesktopBrowserPasswordImportResults;

/** A path the page names for a dropped file: a real one is short and has no NUL byte. */
const DROPPED_PATH_MAX_CHARS = 4096;
/** One answer for every reason a dropped file is refused, so the reply cannot tell whether a path exists. */
const DROPPED_FILE_REFUSED = 'That file cannot be imported. Drop a password export (CSV) saved on this PC.';

export interface PasswordImportFlowOptions {
  downloadsDirectory: string;
  vault: Pick<CredentialVault, 'mergeImportTracked' | 'revertImport'>;
  seal: (plaintext: string) => Buffer;
  unseal: (sealed: Buffer) => string;
  encryptionAvailable: () => boolean;
  openChrome?: () => Promise<boolean>;
  env?: NodeJS.ProcessEnv;
  /** Test seam: the platform whose path rules apply to a dropped file. */
  platform?: NodeJS.Platform;
  /** Test seam: timing and the directory watcher of the Downloads guide. */
  guide?: Partial<PasswordCsvGuideOptions>;
}

export class PasswordImportFlow {
  readonly session: PasswordImportSession;
  private readonly guide: PasswordCsvGuide;

  constructor(private readonly options: PasswordImportFlowOptions) {
    this.session = new PasswordImportSession({ vault: options.vault, seal: options.seal, unseal: options.unseal });
    this.guide = new PasswordCsvGuide({ ...options.guide, directory: options.downloadsDirectory });
  }

  /** The dialog closed (or the app is quitting): stop watching and forget what could be undone. */
  close(): void {
    this.guide.stop();
    this.session.dispose();
  }

  async run<Kind extends Command['kind']>(
    command: Extract<Command, { kind: Kind }>,
    chooseFile: () => Promise<string | null>
  ): Promise<Results[Kind]> {
    return (await this.dispatch(command as Command, chooseFile)) as Results[Kind];
  }

  private async dispatch(
    command: Command,
    chooseFile: () => Promise<string | null>
  ): Promise<Results[Command['kind']]> {
    switch (command.kind) {
      case 'guide-start':
        this.guide.start();
        return { syncedFolder: isSyncedFolder(this.options.downloadsDirectory, this.options.env) };
      case 'guide-status':
        return this.guide.status();
      case 'open-chrome':
        return { opened: await (this.options.openChrome ?? openChromeExport)(), address: CHROME_EXPORT_URL };
      case 'pick-file': {
        const path = await chooseFile();
        return { file: path ? await this.accept(path) : null };
      }
      case 'use-dropped-file':
        return { file: await this.acceptDropped(command.path) };
      case 'import-file':
        return await this.importFile(command.token, command.deleteAfter);
      case 'resolve-conflicts': {
        const overwritten = await this.session.resolveConflicts(command.overwrite);
        return { overwritten, canUndo: this.session.canUndo };
      }
      case 'undo':
        return await this.session.undo();
      case 'close':
        this.close();
        return {};
    }
  }

  /** A dropped file: the page named the path, so it is checked with the same guards and refused with one message
   *  whatever the reason, and a Windows path that can reach a share or a device is refused before it is touched. */
  private async acceptDropped(path: unknown): Promise<{ token: string; name: string }> {
    const refused = new PasswordCsvFileError(DROPPED_FILE_REFUSED);
    if (typeof path !== 'string' || !path || path.length > DROPPED_PATH_MAX_CHARS || path.includes('\0')) throw refused;
    if ((this.options.platform ?? process.platform) === 'win32' && isUnsafeWindowsPath(path)) throw refused;
    try {
      return await this.accept(path);
    } catch {
      throw refused;
    }
  }

  /** Checks a file the person chose and remembers it under a token. */
  private async accept(path: string): Promise<{ token: string; name: string }> {
    return this.guide.register(await inspectPasswordCsvFile(path));
  }

  private async importFile(token: string, deleteAfter: boolean): Promise<Results['import-file']> {
    const info = typeof token === 'string' ? this.guide.resolve(token) : undefined;
    if (!info) throw new PasswordCsvFileError('That file is no longer available. Choose it again.');
    if (!this.options.encryptionAvailable()) throw new Error('Credential encryption is unavailable.');
    const parsed = await readAndParse(info);
    const step = await this.session.apply('csv', parsed.entries);
    this.guide.consume(token);
    let deletion: Results['import-file']['deletion'] = 'not-requested';
    if (deleteAfter) deletion = (await deletePasswordCsvFile(info)) ? 'deleted' : 'kept';
    return {
      format: parsed.format,
      added: step.added,
      unchanged: step.unchanged,
      conflicts: this.session.conflictCount,
      malformed: parsed.malformed,
      deletion,
      canUndo: this.session.canUndo,
    };
  }
}

async function readAndParse(info: PasswordCsvFileInfo): Promise<ReturnType<typeof parsePasswordCsv>> {
  const bytes = await readPasswordCsvFile(info);
  try {
    return parsePasswordCsv(decodePasswordCsv(bytes));
  } finally {
    bytes.fill(0);
  }
}
