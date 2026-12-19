import { t } from './i18n';

/** The core's endpoint identifier rule (`assert_webhook_name`): a URL-safe
 *  name of 1-64 characters: lowercase ASCII letters, digits, or hyphens,
 *  starting with a letter or digit. */
export const WEBHOOK_NAME_MAX_LENGTH = 64;
const WEBHOOK_NAME_PATTERN = /^[a-z0-9][a-z0-9-]*$/;

/** Why the trimmed name cannot be saved, in plain words, or '' when it can. */
export function webhookNameProblem(raw: string): string {
  const name = raw.trim();
  if (!name) return t('Enter a webhook name.');
  if (name.length > WEBHOOK_NAME_MAX_LENGTH) return t('Webhook name must be 64 characters or fewer.');
  if (!WEBHOOK_NAME_PATTERN.test(name)) {
    return t('Use only lowercase letters, digits, and hyphens, and start with a letter or digit.');
  }
  return '';
}
