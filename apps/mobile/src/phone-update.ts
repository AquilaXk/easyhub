// Explicit manual Update controller for mobile web shell / PWA updates:
// never forces a surprise background reload when a new version arrives;
// exposes a waiting state so the UI displays an explicit manual Update button.

export interface WaitingUpdate {
  readonly version: string;
  readonly detectedAt: number;
}

export interface ManualUpdateController {
  readonly waiting: () => WaitingUpdate | null;
  readonly userTriggeredReload: () => boolean;
  notifyAvailable(version: string): void;
  applyManualUpdate(): Promise<boolean>;
  dismiss(): void;
  subscribe(listener: (waiting: WaitingUpdate | null) => void): () => void;
}

export function createManualUpdateController(options: {
  readonly applyUpdate: () => Promise<void> | void;
  readonly now?: () => number;
}): ManualUpdateController {
  const now = options.now ?? Date.now;
  const listeners = new Set<(waiting: WaitingUpdate | null) => void>();
  let current: WaitingUpdate | null = null;
  let dismissedVersion = '';
  let applying = false;
  let triggeredReload = false;

  const emit = (): void => {
    for (const listener of [...listeners]) listener(current);
  };

  return {
    waiting: () => current,
    userTriggeredReload: () => triggeredReload,

    notifyAvailable(version: string): void {
      const clean = version.trim() || 'latest';
      if (clean === dismissedVersion || current?.version === clean) return;
      current = { version: clean, detectedAt: now() };
      emit();
    },

    async applyManualUpdate(): Promise<boolean> {
      if (!current || applying) return false;
      applying = true;
      triggeredReload = true;
      try {
        await options.applyUpdate();
        current = null;
        emit();
        return true;
      } finally {
        applying = false;
      }
    },

    dismiss(): void {
      if (!current) return;
      dismissedVersion = current.version;
      current = null;
      emit();
    },

    subscribe(listener: (waiting: WaitingUpdate | null) => void): () => void {
      listeners.add(listener);
      listener(current);
      return () => {
        listeners.delete(listener);
      };
    },
  };
}
