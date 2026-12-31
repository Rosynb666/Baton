import { useId, useLayoutEffect, useRef, type ReactNode } from 'react';
import { X } from 'lucide-react';
import { isComposingKey } from '../utils/keyboard';

interface BatonModalProps {
  title: string;
  subtitle?: string;
  variant: string;
  actions?: ReactNode;
  busy?: boolean;
  onClose: () => void;
  children: ReactNode;
}

/** The browser manages focus, tab containment, background inertness and Escape.
 * Only dismiss a backdrop click that started there, not text-selection drags. */
export function BatonModal({ title, subtitle, variant, actions, busy, onClose, children }: BatonModalProps) {
  const ref = useRef<HTMLDialogElement>(null);
  const pressedOutside = useRef(false);
  const id = useId();
  useLayoutEffect(() => {
    const dialog = ref.current!;
    // Older embedded web views do not implement the dialog methods.
    const native = typeof dialog.showModal === 'function';
    if (native) dialog.showModal();
    else dialog.setAttribute('open', '');
    const initial =
      dialog.querySelector<HTMLElement>('[data-initial-focus]') ??
      dialog.querySelector<HTMLElement>('.modal-title');
    initial?.focus({ preventScroll: true });
    return () => {
      if (native) dialog.close();
      else dialog.removeAttribute('open');
    };
  }, []);

  return (
    <dialog
      ref={ref}
      className={`baton-modal dialog-${variant}`}
      role="dialog"
      aria-modal="true"
      aria-labelledby={id}
      aria-describedby={subtitle ? `${id}-description` : undefined}
      onKeyDown={(event) => {
        if (isComposingKey(event.nativeEvent)) return;
        if (event.key === 'Escape' && !busy && typeof ref.current?.showModal !== 'function') onClose();
      }}
      onCancel={(event) => {
        event.preventDefault();
        if (!busy) onClose();
      }}
      onPointerDown={(event) => {
        pressedOutside.current = event.target === event.currentTarget;
      }}
      onClick={(event) => {
        if (!busy && pressedOutside.current && event.target === event.currentTarget) onClose();
        pressedOutside.current = false;
      }}
    >
      <div className="modal-card">
        <div className="modal-header">
          <div className="dialog-heading">
            <h2 className="modal-title" id={id} title={title} tabIndex={-1}>
              {title}
            </h2>
            {subtitle && (
              <p className="modal-subtitle" id={`${id}-description`} title={subtitle}>
                {subtitle}
              </p>
            )}
          </div>
          {actions && <div className="dialog-actions">{actions}</div>}
          <button
            className="btn btn-icon btn-ghost"
            type="button"
            disabled={busy}
            onClick={onClose}
            aria-label="关闭"
            title="关闭（Esc）"
          >
            <X size={16} strokeWidth={1.5} />
          </button>
        </div>
        {children}
      </div>
    </dialog>
  );
}
