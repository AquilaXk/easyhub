/** The `browser` a second PC's EasyHub desktop window reports in its pairing
 *  claim. It only labels the approval prompt. */
export const EASYHUB_DESKTOP_CLIENT_BROWSER = 'EasyHub Desktop';

/** The `browser` the EasyHub phone app (native shell) reports in its claim. */
export const EASYHUB_APP_CLIENT_BROWSER = 'EasyHub App';

export type RemoteClientKind = 'app' | 'pc' | 'browser';

/** What kind of device a paired client is, from the label it reported. */
export function remoteClientKind(browser: string): RemoteClientKind {
  if (browser === EASYHUB_DESKTOP_CLIENT_BROWSER) return 'pc';
  if (browser === EASYHUB_APP_CLIENT_BROWSER) return 'app';
  return 'browser';
}
