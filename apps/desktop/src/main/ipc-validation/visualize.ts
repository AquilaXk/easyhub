import { requiredString } from '../../shared/scm-input';
import {
  type DesktopVisualizeTabCommand,
  MAX_VISUALIZE_INLINE_BYTES,
  VISUALIZE_INLINE_KINDS,
  type VisualizeInlineContent,
} from '../../shared/visualize';
import { requiredSessionId } from '../desktop-state';

const visualizeVersionNumber = (value: unknown): number => {
  if (typeof value !== 'number' || !Number.isInteger(value) || value < 1 || value > 1_000_000_000) {
    throw new TypeError('visualize version must be a positive integer.');
  }
  return value;
};

type VisualizeCommandInput = Record<string, unknown>;
type VisualizeTabBase = { sessionId: string; tabId: string };

const isVisualizePaneIndex = (pane: unknown): pane is number =>
  typeof pane === 'number' && Number.isInteger(pane) && pane >= 0 && pane <= 15;

/** The renderer's visualize tab click/close/version step:
 *  `{ sessionId, tabId, action, version?, compare? }`. */
export function requiredVisualizeTabCommand(value: unknown): DesktopVisualizeTabCommand {
  const command = value && typeof value === 'object' ? (value as Record<string, unknown>) : {};
  const action = command.action;
  if (
    action !== 'activate' &&
    action !== 'close' &&
    action !== 'version' &&
    action !== 'restore' &&
    action !== 'network' &&
    action !== 'reopen' &&
    action !== 'render' &&
    action !== 'blocked' &&
    action !== 'history' &&
    action !== 'export' &&
    action !== 'thumbnail'
  ) {
    throw new TypeError(
      'visualize command action must be activate, close, version, restore, network, reopen, render, blocked, history, export, or thumbnail.'
    );
  }
  if (action === 'history') {
    return {
      sessionId: requiredSessionId(command.sessionId),
      tabId: '',
      action,
      entry: requiredString(command.entry, 'visualize history entry', 64),
    };
  }
  const base = {
    sessionId: requiredSessionId(command.sessionId),
    tabId: requiredString(command.tabId, 'visualize tab id', 64),
  };
  if (action === 'export') return visualizeExportCommand(base, command);
  if (action === 'reopen') return visualizeReopenCommand(base, command);
  if (action === 'network') {
    if (typeof command.allow !== 'boolean') throw new TypeError('visualize network allow must be a boolean.');
    return { ...base, action, allow: command.allow };
  }
  if (action === 'version') return visualizeVersionCommand(base, command);
  if (action === 'render') return visualizeRenderCommand(base, command);
  if (action === 'blocked') return visualizeBlockedCommand(base, command);
  if (action === 'restore') return visualizeRestoreCommand(base, command);
  if (action === 'thumbnail') {
    const { version } = command;
    if (typeof version !== 'number' || !Number.isInteger(version) || version < 0 || version > 1_000_000) {
      throw new TypeError('visualize thumbnail version is invalid.');
    }
    return { ...base, action, version };
  }
  return { ...base, action };
}

function visualizeExportCommand(base: VisualizeTabBase, command: VisualizeCommandInput): DesktopVisualizeTabCommand {
  const { format, pane } = command;
  if (format !== 'png' && format !== 'pdf' && format !== 'project') {
    throw new TypeError('visualize export format must be png, pdf, or project.');
  }
  if (pane !== undefined && !isVisualizePaneIndex(pane)) {
    throw new TypeError('visualize pane index is invalid.');
  }
  return { ...base, action: 'export', format, ...(pane !== undefined ? { pane } : {}) };
}

/** A closed tab's file targets, from its chat card: 1-3 paths, never URLs;
 *  or the inline content it showed (fully validated again by the open). */
function visualizeReopenCommand(base: VisualizeTabBase, command: VisualizeCommandInput): DesktopVisualizeTabCommand {
  const label = typeof command.label === 'string' && command.label ? { label: command.label } : {};
  const content = command.content;
  if (content !== undefined) {
    const item = content && typeof content === 'object' ? (content as Record<string, unknown>) : {};
    if (
      !VISUALIZE_INLINE_KINDS.some((kind) => kind === item.kind) ||
      typeof item.source !== 'string' ||
      item.source.length > MAX_VISUALIZE_INLINE_BYTES ||
      (item.title !== undefined && (typeof item.title !== 'string' || item.title.length > 120)) ||
      (command.label !== undefined && (typeof command.label !== 'string' || command.label.length > 120))
    ) {
      throw new TypeError('visualize reopen content is invalid.');
    }
    return {
      ...base,
      action: 'reopen',
      targets: [],
      content: {
        kind: item.kind as VisualizeInlineContent['kind'],
        source: item.source,
        ...(typeof item.title === 'string' && item.title ? { title: item.title } : {}),
      },
      ...label,
    };
  }
  const targets = command.targets;
  if (
    !Array.isArray(targets) ||
    targets.length < 1 ||
    targets.length > 3 ||
    targets.some(
      (target) =>
        typeof target !== 'string' || !target.trim() || target.length > 4096 || /^[a-z][a-z0-9+.-]*:\/\//i.test(target)
    )
  ) {
    throw new TypeError('visualize reopen targets must be 1-3 file paths.');
  }
  if (command.label !== undefined && (typeof command.label !== 'string' || command.label.length > 120)) {
    throw new TypeError('visualize reopen label is invalid.');
  }
  return { ...base, action: 'reopen', targets: [...targets], ...label };
}

function visualizeVersionCommand(base: VisualizeTabBase, command: VisualizeCommandInput): DesktopVisualizeTabCommand {
  if (command.compare !== undefined && typeof command.compare !== 'boolean') {
    throw new TypeError('visualize compare must be a boolean.');
  }
  return {
    ...base,
    action: 'version',
    version: command.version === null ? null : visualizeVersionNumber(command.version),
    ...(command.compare === true ? { compare: true } : {}),
  };
}

/** An inline pane's render result; a failure carries its (clipped) error. */
function visualizeRenderCommand(base: VisualizeTabBase, command: VisualizeCommandInput): DesktopVisualizeTabCommand {
  const { pane, error } = command;
  if (!isVisualizePaneIndex(pane)) {
    throw new TypeError('visualize pane index is invalid.');
  }
  if (error !== undefined && typeof error !== 'string') throw new TypeError('visualize render error must be text.');
  return {
    ...base,
    action: 'render',
    pane,
    renderId: requiredString(command.renderId, 'visualize render id', 128),
    ...(error ? { error: error.slice(0, 4000) } : {}),
  };
}

/** A refused outside request of a remote page frame: the address and the kind of request. */
function visualizeBlockedCommand(base: VisualizeTabBase, command: VisualizeCommandInput): DesktopVisualizeTabCommand {
  const { pane, resource } = command;
  if (!isVisualizePaneIndex(pane)) throw new TypeError('visualize pane index is invalid.');
  if (typeof resource !== 'string' || !/^[A-Za-z]{1,24}$/.test(resource)) {
    throw new TypeError('visualize blocked resource is invalid.');
  }
  return {
    ...base,
    action: 'blocked',
    pane,
    url: requiredString(command.url, 'visualize blocked url', 2048),
    resource,
  };
}

/** The page assets the user confirmed the restore may also overwrite. */
function visualizeRestoreCommand(base: VisualizeTabBase, command: VisualizeCommandInput): DesktopVisualizeTabCommand {
  const assets = command.assets;
  if (
    assets !== undefined &&
    (!Array.isArray(assets) ||
      assets.length > 64 ||
      assets.some((rel) => typeof rel !== 'string' || !rel || rel.length > 1024))
  ) {
    throw new TypeError('visualize restore assets must be a list of file paths.');
  }
  return {
    ...base,
    action: 'restore',
    version: visualizeVersionNumber(command.version),
    ...(Array.isArray(assets) && assets.length ? { assets: [...assets] } : {}),
  };
}

/** The pane a `data-choice` pick came from: `{ sessionId, tabId, pane }`. */
export function requiredVisualizeGestureTarget(value: unknown): { sessionId: string; tabId: string; pane: number } {
  const target = value && typeof value === 'object' ? (value as Record<string, unknown>) : {};
  const { sessionId, tabId } = requiredVisualizeTabCommand({ ...target, action: 'activate' });
  const pane = target.pane;
  if (!isVisualizePaneIndex(pane)) {
    throw new TypeError('visualize pane index is invalid.');
  }
  return { sessionId, tabId, pane };
}

/** A visualize pin's crop area: `{ x, y, width, height }` in window CSS px. */
export function requiredVisualizeCaptureRect(value: unknown): { x: number; y: number; width: number; height: number } {
  const rect = value && typeof value === 'object' ? (value as Record<string, unknown>) : {};
  const coordinate = (key: 'x' | 'y' | 'width' | 'height', min: number): number => {
    const number = rect[key];
    if (typeof number !== 'number' || !Number.isFinite(number) || number < min || number > 100_000) {
      throw new TypeError(`visualize capture ${key} is invalid.`);
    }
    return number;
  };
  return {
    x: coordinate('x', 0),
    y: coordinate('y', 0),
    width: coordinate('width', 1),
    height: coordinate('height', 1),
  };
}

/** The visualize panel's content size: `{ width, height }` in CSS px. */
export function requiredVisualizePanelSize(value: unknown): { width: number; height: number } {
  const size = value && typeof value === 'object' ? (value as Record<string, unknown>) : {};
  const side = (key: 'width' | 'height'): number => {
    const number = size[key];
    if (typeof number !== 'number' || !Number.isFinite(number) || number < 1 || number > 100_000) {
      throw new TypeError(`visualize panel ${key} is invalid.`);
    }
    return Math.round(number);
  };
  return { width: side('width'), height: side('height') };
}
