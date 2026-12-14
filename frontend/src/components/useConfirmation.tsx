import { useEffect, useId, useRef, useState } from "react";
import { AppDialog } from "./AppDialog";
import { DialogFocusBoundary } from "./DialogFocusBoundary";

type Prompt = { title: string; message: string; action: string; danger?: boolean };

export function useConfirmation() {
  const [prompt, setPrompt] = useState<Prompt | null>(null);
  const pending = useRef<((accept: boolean) => void) | null>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const id = useId();
  useEffect(
    () => () => {
      pending.current?.(false);
      pending.current = null;
    },
    [],
  );

  function finish(accept = false) {
    pending.current?.(accept);
    pending.current = null;
    setPrompt(null);
  }
  function ask(next: Prompt) {
    if (pending.current) return Promise.resolve(false);
    return new Promise<boolean>((resolve) => {
      pending.current = resolve;
      setPrompt(next);
    });
  }
  const dialog = prompt && (
    <AppDialog
      className="modal delete-confirmation"
      role="alertdialog"
      labelledBy={id}
      describedBy={id + "-message"}
      initialFocus={cancel}
      onClose={() => finish()}
    >
      <DialogFocusBoundary>
        <div className="modal-header">
          <h2 id={id}>{prompt.title}</h2>
        </div>
        <p id={id + "-message"}>{prompt.message}</p>
        <div className="modal-actions">
          <button type="button" className="button" ref={cancel} onClick={() => finish()}>
            取消
          </button>
          <button
            type="button"
            className={prompt.danger ? "button danger" : "button primary"}
            onClick={() => finish(true)}
          >
            {prompt.action}
          </button>
        </div>
      </DialogFocusBoundary>
    </AppDialog>
  );
  return { ask, dialog, cancel: () => finish() };
}
