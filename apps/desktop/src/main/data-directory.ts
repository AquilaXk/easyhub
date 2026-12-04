import { homedir } from 'node:os';
import { join } from 'node:path';

/** Where the host publishes its script, its discovery file, and run history. */
export function easyhubDataDirectory(): string {
  return process.env.EASYHUB_DATA_DIR || join(process.env.EASYHUB_HOME || join(homedir(), '.easyhub'), 'data');
}
