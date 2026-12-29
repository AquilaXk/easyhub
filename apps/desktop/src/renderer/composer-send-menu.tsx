// Accessible Send-button menu triggered by right-click or long-press (450ms)
// while a turn is busy, offering "Insert now" and "Run after this task".
import {
  type KeyboardEvent,
  type MouseEvent,
  type PointerEvent,
  type ReactNode,
  useCallback,
  useEffect,
  useRef,
  useState,
} from 'react';
import { t } from './i18n';

export const SEND_MENU_LONG_PRESS_MS = 450;
const LONG_PRESS_MOVE_TOLERANCE_PX = 8;

export interface ComposerSendMenuProps {
  /** Menu is enabled only when a turn is busy and there is sendable input. */
  enabled: boolean;
  onInsertNow(): void;
  onRunAfterTask(): void;
  children: ReactNode;
}

export function ComposerSendMenu({ enabled, onInsertNow, onRunAfterTask, children }: ComposerSendMenuProps) {
  const [open, setOpen] = useState(false);
  const [activeIndex, setActiveIndex] = useState(0);
  const hostRef = useRef<HTMLSpanElement | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pressOriginRef = useRef<{ x: number; y: number } | null>(null);
  const suppressNextClickRef = useRef(false);

  const clearTimer = useCallback(() => {
    if (timerRef.current !== null) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    pressOriginRef.current = null;
  }, []);

  useEffect(() => {
    if (!enabled && open) setOpen(false);
  }, [enabled, open]);

  useEffect(() => clearTimer, [clearTimer]);

  useEffect(() => {
    if (!open) return undefined;
    const onPointerDown = (event: globalThis.PointerEvent) => {
      const target = event.target as Node | null;
      if (hostRef.current && target && hostRef.current.contains(target)) return;
      setOpen(false);
    };
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        setOpen(false);
      }
    };
    document.addEventListener('pointerdown', onPointerDown, true);
    document.addEventListener('keydown', onKeyDown, true);
    queueMicrotask(() => {
      const first = menuRef.current?.querySelector<HTMLButtonElement>('[role="menuitem"]');
      first?.focus();
    });
    return () => {
      document.removeEventListener('pointerdown', onPointerDown, true);
      document.removeEventListener('keydown', onKeyDown, true);
    };
  }, [open]);

  const openMenu = () => {
    setActiveIndex(0);
    setOpen(true);
  };

  const handleContextMenu = (event: MouseEvent<HTMLSpanElement>) => {
    if (!enabled) return;
    event.preventDefault();
    clearTimer();
    openMenu();
  };

  const handlePointerDown = (event: PointerEvent<HTMLSpanElement>) => {
    if (!enabled || event.button !== 0) return;
    clearTimer();
    pressOriginRef.current = { x: event.clientX, y: event.clientY };
    timerRef.current = setTimeout(() => {
      timerRef.current = null;
      pressOriginRef.current = null;
      suppressNextClickRef.current = true;
      openMenu();
    }, SEND_MENU_LONG_PRESS_MS);
  };

  const handlePointerMove = (event: PointerEvent<HTMLSpanElement>) => {
    const origin = pressOriginRef.current;
    if (!origin) return;
    const dx = Math.abs(event.clientX - origin.x);
    const dy = Math.abs(event.clientY - origin.y);
    if (dx > LONG_PRESS_MOVE_TOLERANCE_PX || dy > LONG_PRESS_MOVE_TOLERANCE_PX) clearTimer();
  };

  const handleClickCapture = (event: MouseEvent<HTMLSpanElement>) => {
    if (!suppressNextClickRef.current) return;
    suppressNextClickRef.current = false;
    // Never suppress clicks intended for items inside the opened menu.
    if (menuRef.current?.contains(event.target as Node)) return;
    event.preventDefault();
    event.stopPropagation();
  };

  const choose = (action: () => void) => {
    setOpen(false);
    action();
  };

  const handleMenuKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const items = menuRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]');
    if (!items || items.length === 0) return;
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      const next = (activeIndex + (event.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length;
      setActiveIndex(next);
      items[next]?.focus();
    } else if (event.key === 'Escape') {
      event.preventDefault();
      setOpen(false);
    }
  };

  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: wrapper delegates context-menu and long-press gestures for its native send button child
    <span
      ref={hostRef}
      className="composer-send-menu-host"
      onContextMenu={handleContextMenu}
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={clearTimer}
      onPointerCancel={clearTimer}
      onPointerLeave={clearTimer}
      onClickCapture={handleClickCapture}
    >
      {children}
      {open && enabled && (
        <div
          ref={menuRef}
          className="composer-send-menu"
          role="menu"
          aria-label={t('Send options')}
          onKeyDown={handleMenuKeyDown}
        >
          <button
            type="button"
            role="menuitem"
            className="composer-send-menu-item"
            data-action="insert-now"
            onClick={() => choose(onInsertNow)}
          >
            <span className="composer-send-menu-label">{t('Insert now')}</span>
            <small className="composer-send-menu-desc">{t('Send into the running turn right away')}</small>
          </button>
          <button
            type="button"
            role="menuitem"
            className="composer-send-menu-item"
            data-action="run-after"
            onClick={() => choose(onRunAfterTask)}
          >
            <span className="composer-send-menu-label">{t('Run after this task')}</span>
            <small className="composer-send-menu-desc">{t('Queue until the current task finishes')}</small>
          </button>
        </div>
      )}
    </span>
  );
}
