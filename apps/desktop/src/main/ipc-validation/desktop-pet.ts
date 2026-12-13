import {
  DESKTOP_PET_APPROVAL_ROWS_MAX,
  DESKTOP_PET_APPROVAL_TEXT_MAX,
  DESKTOP_PET_APPROVALS_MAX,
  DESKTOP_PET_COMMANDS,
  DESKTOP_PET_MAX_LAYERS,
  DESKTOP_PET_MAX_TEXT,
  DESKTOP_PET_OPTIONS,
  DESKTOP_PET_REPLY_MAX,
  DESKTOP_PET_SCALES,
  DESKTOP_PET_THEME_VARS,
  type DesktopPetApproval,
  type DesktopPetApprovalRow,
  type DesktopPetBubble,
  type DesktopPetCommand,
  type DesktopPetComposer,
  type DesktopPetDrag,
  type DesktopPetLayers,
  type DesktopPetOption,
  type DesktopPetRect,
  type DesktopPetState,
  type DesktopPetTheme,
} from '../../shared/desktop-pet';
import { requiredString } from '../../shared/scm-input';
import { requiredSessionId } from '../desktop-state';
import { hasControlCharacter } from '../ipc-control-chars';
import { requiredToolApprovalDecision } from './models-and-approvals';

// ---- Desktop pet (main/desktop-pet-window.ts) --------------------------------

const PET_KEY_MAX = 256;
const PET_NAME_MAX = 200;
const PET_AVATAR_MAX = 4_096;
const PET_MEMBERS_MAX = 4;

function petObject(value: unknown, name: string): Record<string, unknown> {
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new TypeError(`${name} must be an object.`);
  return value as Record<string, unknown>;
}

function petText(value: unknown, name: string, maximum: number): string {
  if (typeof value !== 'string' || value.length > maximum || hasControlCharacter(value)) {
    throw new TypeError(`${name} is invalid.`);
  }
  return value;
}

function requiredDesktopPetBubble(value: unknown): DesktopPetBubble {
  const bubble = petObject(value, 'pet bubble');
  const kind = bubble.kind;
  if (kind === 'idle' || kind === 'working') return { kind };
  if (kind === 'approval') return requiredDesktopPetApprovalBubble(bubble);
  if (kind !== 'reply') throw new TypeError('pet bubble kind is invalid.');
  const key = petText(bubble.key, 'pet bubble key', PET_KEY_MAX);
  // Markdown source: line breaks, no other control characters.
  if (typeof bubble.text !== 'string' || bubble.text.length > DESKTOP_PET_REPLY_MAX) {
    throw new TypeError('pet bubble text is invalid.');
  }
  for (const line of bubble.text.split('\n')) petText(line, 'pet bubble text', DESKTOP_PET_REPLY_MAX);
  return { kind, key, text: bubble.text };
}

/** Text with line breaks and no other control characters. */
function petLines(value: unknown, name: string, maximum: number): string {
  if (typeof value !== 'string' || value.length > maximum) throw new TypeError(`${name} is invalid.`);
  for (const line of value.split('\n')) petText(line, name, maximum);
  return value;
}

function petIndex(value: unknown, name: string, rows: number): number {
  if (!Number.isInteger(value) || (value as number) < -1 || (value as number) >= rows) {
    throw new TypeError(`${name} is invalid.`);
  }
  return value as number;
}

/** The approval bubble: "!" alone, or the requests it can show. */
function requiredDesktopPetApprovalBubble(bubble: Record<string, unknown>): DesktopPetBubble {
  if (bubble.approvals === undefined) return { kind: 'approval' };
  if (!Array.isArray(bubble.approvals) || bubble.approvals.length > DESKTOP_PET_APPROVALS_MAX) {
    throw new TypeError('pet approvals are invalid.');
  }
  const approvals = bubble.approvals.map((entry): DesktopPetApproval => {
    const item = petObject(entry, 'pet approval');
    if (!Array.isArray(item.rows) || item.rows.length > DESKTOP_PET_APPROVAL_ROWS_MAX) {
      throw new TypeError('pet approval rows are invalid.');
    }
    const rows = item.rows.map((row): DesktopPetApprovalRow => {
      const input = petObject(row, 'pet approval row');
      return {
        label: petText(input.label, 'pet approval label', PET_NAME_MAX),
        ...(input.desc === undefined ? {} : { desc: petText(input.desc, 'pet approval hint', PET_NAME_MAX) }),
        decision: requiredToolApprovalDecision(input.decision),
      };
    });
    return {
      id: requiredString(item.id, 'pet approval id', 1_024),
      title: petText(item.title, 'pet approval title', PET_NAME_MAX),
      requester: petText(item.requester, 'pet approval requester', PET_NAME_MAX),
      detail: petText(item.detail, 'pet approval detail', DESKTOP_PET_APPROVAL_TEXT_MAX),
      full: petLines(item.full, 'pet approval text', DESKTOP_PET_APPROVAL_TEXT_MAX),
      note: petLines(item.note, 'pet approval note', DESKTOP_PET_APPROVAL_TEXT_MAX),
      inline: item.inline === true && rows.length > 0,
      rows,
      primary: petIndex(item.primary, 'pet approval primary', rows.length),
      deny: petIndex(item.deny, 'pet approval deny', rows.length),
    };
  });
  const total = Number(bubble.total);
  return {
    kind: 'approval',
    approvals,
    total: Number.isInteger(total) && total >= approvals.length && total <= 10_000 ? total : approvals.length,
  };
}

/** A plain JSON look (mascot picks or custom file names), bounded. */
function petAvatar(value: unknown): unknown {
  if (value === null || value === undefined) return null;
  const text = JSON.stringify(petObject(value, 'pet avatar'));
  if (text.length > PET_AVATAR_MAX) throw new TypeError('pet avatar is too large.');
  return JSON.parse(text);
}

/** The app window's published state for Mixy's chat: no field
 *  beyond the session id, the bubble and the face is kept. */
export function requiredDesktopPetState(value: unknown): DesktopPetState {
  const state = petObject(value, 'pet state');
  const sessionId = state.sessionId === '' ? '' : requiredSessionId(state.sessionId);
  const face = petObject(state.face, 'pet face');
  if (!Array.isArray(face.members) || face.members.length > PET_MEMBERS_MAX) {
    throw new TypeError('pet face members are invalid.');
  }
  return {
    sessionId,
    bubble: requiredDesktopPetBubble(state.bubble),
    face: {
      room: face.room === true,
      members: face.members.map((entry) => {
        const member = petObject(entry, 'pet member');
        return {
          id: requiredString(member.id, 'pet member id', PET_KEY_MAX),
          name: petText(member.name, 'pet member name', PET_NAME_MAX),
          avatar: petAvatar(member.avatar),
        };
      }),
    },
    quiet: state.quiet === true,
  };
}

/** A quick message: plain text, trimmed, within the send limit. */
export function requiredDesktopPetText(value: unknown): string {
  return requiredString(value, 'pet message', DESKTOP_PET_MAX_TEXT);
}

export function requiredDesktopPetDrag(value: unknown): DesktopPetDrag {
  const drag = petObject(value, 'pet drag');
  const { phase, screenX, screenY } = drag;
  if (phase !== 'start' && phase !== 'move' && phase !== 'end') throw new TypeError('pet drag phase is invalid.');
  if (!Number.isFinite(screenX) || !Number.isFinite(screenY)) throw new TypeError('pet drag point is invalid.');
  return { phase, screenX: Math.round(screenX as number), screenY: Math.round(screenY as number) };
}

/** The app window's composer card (CSS px), or null when none shows. */
export function requiredDesktopPetComposerRect(value: unknown): DesktopPetRect | null {
  if (value === null) return null;
  const rect = petObject(value, 'pet composer rect');
  const out = { x: 0, y: 0, width: 0, height: 0 };
  for (const key of ['x', 'y', 'width', 'height'] as const) {
    const number = rect[key];
    if (typeof number !== 'number' || !Number.isFinite(number) || Math.abs(number) > 100_000) {
      throw new TypeError('pet composer rect is invalid.');
    }
    out[key] = Math.round(number);
  }
  if (out.width < 0 || out.height < 0) throw new TypeError('pet composer rect is invalid.');
  return out;
}

/** The composer card plus its island pill's centre line (CSS px; null when
 *  no pill shows), or null when no card shows. */
export function requiredDesktopPetComposer(value: unknown): DesktopPetComposer | null {
  const rect = requiredDesktopPetComposerRect(value);
  if (!rect) return null;
  const { transcript } = value as { transcript?: unknown };
  const column = requiredDesktopPetTranscriptColumn(transcript);
  return { ...requiredDesktopPetIsland(rect, value), ...(column ? { transcript: column } : {}) };
}

function petCoordinate(number: unknown, what: string): number {
  if (typeof number !== 'number' || !Number.isFinite(number) || Math.abs(number) > 100_000) {
    throw new TypeError(`pet composer ${what} is invalid.`);
  }
  return Math.round(number);
}

/** The transcript column beside the card (left ≤ right), or none. */
function requiredDesktopPetTranscriptColumn(value: unknown): DesktopPetComposer['transcript'] {
  if (value === undefined || value === null) return undefined;
  if (typeof value !== 'object') throw new TypeError('pet composer transcript is invalid.');
  const { left, right, bottom } = value as { left?: unknown; right?: unknown; bottom?: unknown };
  const column = {
    left: petCoordinate(left, 'transcript'),
    right: petCoordinate(right, 'transcript'),
    bottom: petCoordinate(bottom, 'transcript'),
  };
  if (column.right < column.left) throw new TypeError('pet composer transcript is invalid.');
  return column;
}

function requiredDesktopPetIsland(rect: DesktopPetRect, value: unknown): DesktopPetComposer {
  const { island, islandSpan } = value as { island?: unknown; islandSpan?: unknown };
  if (island === undefined || island === null) return { ...rect, island: null };
  const line = petCoordinate(island, 'island');
  if (islandSpan === undefined || islandSpan === null) return { ...rect, island: line };
  if (typeof islandSpan !== 'object') throw new TypeError('pet composer island is invalid.');
  const span = islandSpan as { left?: unknown; right?: unknown; top?: unknown };
  const left = petCoordinate(span.left, 'island');
  const right = petCoordinate(span.right, 'island');
  const top = petCoordinate(span.top, 'island');
  if (right < left || top > line) throw new TypeError('pet composer island is invalid.');
  return { ...rect, island: line, islandSpan: { left, right, top } };
}

/** The bot's size: one of the offered percentages (50–200, step 10). */
export function requiredDesktopPetScale(value: unknown): number {
  if (typeof value !== 'number' || !DESKTOP_PET_SCALES.includes(value)) {
    throw new TypeError('pet scale is invalid.');
  }
  return value;
}

/** One overlay option Settings sets by name, with its on/off value. */
export function requiredDesktopPetOption(name: unknown, value: unknown): { name: DesktopPetOption; value: boolean } {
  if (typeof name !== 'string' || !(DESKTOP_PET_OPTIONS as readonly string[]).includes(name)) {
    throw new TypeError('pet option is invalid.');
  }
  if (typeof value !== 'boolean') throw new TypeError('pet option value must be a boolean.');
  return { name: name as DesktopPetOption, value };
}

/** The app's open floating layers: the backdrop flag and at most
 *  DESKTOP_PET_MAX_LAYERS transient rects (CSS px). */
export function requiredDesktopPetLayers(value: unknown): DesktopPetLayers {
  const { backdrop, rects } = petObject(value, 'pet layers');
  if (typeof backdrop !== 'boolean') throw new TypeError('pet layers backdrop must be a boolean.');
  if (!Array.isArray(rects) || rects.length > DESKTOP_PET_MAX_LAYERS) throw new TypeError('pet layers are invalid.');
  return {
    backdrop,
    rects: rects.map((rect) => {
      const checked = requiredDesktopPetComposerRect(rect);
      if (!checked) throw new TypeError('pet layer is invalid.');
      return checked;
    }),
  };
}

const PET_THEME_VALUE_MAX = 400;

/** The app's chat look for the pet: only the listed tokens, plain values
 *  (no url(), no rule breaks). */
export function requiredDesktopPetTheme(value: unknown): DesktopPetTheme {
  const theme = petObject(value, 'pet theme');
  if (theme.scheme !== 'light' && theme.scheme !== 'dark') throw new TypeError('pet theme scheme is invalid.');
  const raw = petObject(theme.vars, 'pet theme vars');
  const vars: Record<string, string> = {};
  for (const name of DESKTOP_PET_THEME_VARS) {
    const entry = raw[name];
    if (entry === undefined) continue;
    if (
      typeof entry !== 'string' ||
      entry.length > PET_THEME_VALUE_MAX ||
      /[;{}<>\\]/.test(entry) ||
      [...entry].some((char) => char.charCodeAt(0) <= 0x1f) ||
      /url\s*\(/i.test(entry)
    ) {
      throw new TypeError(`pet theme value ${name} is invalid.`);
    }
    vars[name] = entry.trim();
  }
  return { scheme: theme.scheme, vars };
}

export function requiredDesktopPetCommand(value: unknown): DesktopPetCommand {
  if (typeof value !== 'string' || !(DESKTOP_PET_COMMANDS as readonly string[]).includes(value)) {
    throw new TypeError('pet command is invalid.');
  }
  return value as DesktopPetCommand;
}

/** An arrow-key nudge: at most 64px on each axis. */
export function requiredDesktopPetNudge(dx: unknown, dy: unknown): { dx: number; dy: number } {
  if (!Number.isFinite(dx) || !Number.isFinite(dy)) throw new TypeError('pet nudge is invalid.');
  const bound = (value: number) => Math.max(-64, Math.min(64, Math.round(value)));
  return { dx: bound(dx as number), dy: bound(dy as number) };
}
