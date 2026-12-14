interface PowerEventSource {
  on(event: 'lock-screen' | 'suspend', listener: () => void): unknown;
  removeListener(event: 'lock-screen' | 'suspend', listener: () => void): unknown;
}

type DisplayMetricsListener = (event: unknown, display: unknown, changedMetrics: string[]) => void;

interface DisplayEventSource {
  on(event: 'display-added' | 'display-removed', listener: () => void): unknown;
  on(event: 'display-metrics-changed', listener: DisplayMetricsListener): unknown;
  removeListener(event: 'display-added' | 'display-removed', listener: () => void): unknown;
  removeListener(event: 'display-metrics-changed', listener: DisplayMetricsListener): unknown;
}

/** Geometry and desktop transitions invalidate observations; never auto-resume. */
export function bindComputerEnvironmentGuard(
  power: PowerEventSource,
  displays: DisplayEventSource,
  invalidate: (reason: string) => void
): () => void {
  const unbinders: Array<() => void> = [];
  const bindPower = (event: 'lock-screen' | 'suspend', listener: () => void) => {
    power.on(event, listener);
    unbinders.push(() => power.removeListener(event, listener));
  };
  const bindDisplay = (event: 'display-added' | 'display-removed', listener: () => void) => {
    displays.on(event, listener);
    unbinders.push(() => displays.removeListener(event, listener));
  };
  for (const event of ['lock-screen', 'suspend'] as const) {
    bindPower(event, () => invalidate('desktop_unavailable'));
  }
  for (const event of ['display-added', 'display-removed'] as const) {
    bindDisplay(event, () => invalidate('display_changed'));
  }
  const onMetricsChanged: DisplayMetricsListener = (_event, _display, metrics) => {
    if (metrics?.some((metric) => ['bounds', 'workArea', 'scaleFactor', 'rotation'].includes(metric))) {
      invalidate('display_changed');
    }
  };
  displays.on('display-metrics-changed', onMetricsChanged);
  unbinders.push(() => displays.removeListener('display-metrics-changed', onMetricsChanged));
  return () => {
    for (const unbind of unbinders) unbind();
  };
}
