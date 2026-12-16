import { type CSSProperties, type KeyboardEventHandler, type ReactNode, type RefObject, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { containTab } from "./DialogFocusBoundary";
import { preferenceEvent } from "../preferences";

// Keep desktop window controls available while the dialog blocks the workspace.
export function AppDialog({
  children,
  className,
  labelledBy,
  describedBy,
  onClose,
  initialFocus,
  returnFocus,
  dialogRef,
  dismissOnBackdrop = true,
  onKeyDown,
  dimBackground = true,
  inert = false,
  role = "dialog",
}: {
  children: ReactNode;
  className: string;
  labelledBy: string;
  describedBy?: string;
  onClose: () => void;
  initialFocus?: RefObject<HTMLElement | null>;
  returnFocus?: RefObject<HTMLElement | null>;
  dialogRef?: RefObject<HTMLDialogElement | null>;
  dismissOnBackdrop?: boolean;
  onKeyDown?: KeyboardEventHandler<HTMLDialogElement>;
  dimBackground?: boolean;
  inert?: boolean;
  role?: "dialog" | "alertdialog";
}) {
  const localDialog = useRef<HTMLDialogElement>(null);
  const dialog = dialogRef ?? localDialog;
  const close = useRef(onClose);
  close.current = inert ? () => undefined : onClose;
  const [bounds, setBounds] = useState({ top: 0, left: 0, right: 0, bottom: 0 });

  useLayoutEffect(() => {
    const controls = document.querySelector<HTMLElement>(".desktop-window-controls");
    if (!controls) return;
    function measure() {
      const currentControls = document.querySelector<HTMLElement>(".desktop-window-controls");
      if (!currentControls) return;
      const rect = currentControls.getBoundingClientRect();
      const titlebar = currentControls.closest(".topbar, .sidebar");
      setBounds({
        top: titlebar?.getBoundingClientRect().bottom ?? rect.bottom,
        left: rect.left,
        right: rect.right,
        bottom: rect.bottom,
      });
    }
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(controls);
    let frame = 0;
    const layoutChanged = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(measure);
    };
    window.addEventListener(preferenceEvent, layoutChanged);
    window.addEventListener("resize", measure);
    return () => {
      observer.disconnect();
      cancelAnimationFrame(frame);
      window.removeEventListener(preferenceEvent, layoutChanged);
      window.removeEventListener("resize", measure);
    };
  }, []);

  useLayoutEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    const previousOverflow = document.body.style.overflow;
    document.body.style.overflow = "hidden";
    const node = dialog.current!;
    (
      initialFocus?.current ??
      (previous && node.contains(previous) ? previous : null) ??
      node.querySelector<HTMLElement>("[autofocus], input, button, select, textarea") ??
      node
    ).focus({ preventScroll: true });
    function escape(event: KeyboardEvent) {
      if (event.key !== "Escape" || event.defaultPrevented || event.isComposing) return;
      const open = [...document.querySelectorAll("dialog[open][data-app-dialog]")];
      if (open.at(-1) !== node) return;
      const focusedDialog = (document.activeElement as Element | null)?.closest("dialog[open]");
      if (focusedDialog && focusedDialog !== node) return;
      event.preventDefault();
      event.stopPropagation();
      close.current();
    }
    document.addEventListener("keydown", escape);
    return () => {
      document.removeEventListener("keydown", escape);
      document.body.style.overflow = previousOverflow;
      (returnFocus?.current ?? previous)?.focus({ preventScroll: true });
    };
  }, [dialog, initialFocus, returnFocus]);

  const style = {
    "--app-dialog-top": `${bounds.top}px`,
    "--window-controls-left": `${bounds.left}px`,
    "--window-controls-right": `${bounds.right}px`,
    "--window-controls-bottom": `${bounds.bottom}px`,
  } as CSSProperties;
  return createPortal(
    <div
      className="app-dialog-layer"
      data-desktop={bounds.top > 0 ? "" : undefined}
      style={style}
      inert={inert}
      aria-hidden={inert || undefined}
    >
      {dimBackground && <div className="app-dialog-shade" aria-hidden="true" />}
      <div
        className="app-dialog-dismiss"
        aria-hidden="true"
        onPointerDown={(event) => {
          if (dismissOnBackdrop && event.button === 0) close.current();
        }}
      />
      <dialog
        open
        data-app-dialog
        ref={dialog}
        className={className}
        role={role}
        aria-modal={role === "alertdialog" || undefined}
        aria-labelledby={labelledBy}
        aria-describedby={describedBy}
        tabIndex={-1}
        onKeyDown={(event) => {
          onKeyDown?.(event);
          if (dimBackground && !event.defaultPrevented) containTab(event);
        }}
      >
        {children}
      </dialog>
    </div>,
    (role === "alertdialog" && document.querySelector("dialog[open]:not([data-app-dialog])")) || document.body,
  );
}
