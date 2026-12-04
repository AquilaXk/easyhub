import type { DesktopApi } from '../shared/contract';

declare global {
  interface Window {
    easyhubDesktop: DesktopApi;
  }
}
