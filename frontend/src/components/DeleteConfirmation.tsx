import { useId, useLayoutEffect, useRef, useState } from "react";
import { LoaderCircle, Trash2, X } from "lucide-react";
import { AppDialog } from "./AppDialog";
import { DialogFocusBoundary } from "./DialogFocusBoundary";

export function DeleteConfirmation({ name, module, onClose, onConfirm }: {
  name: string;
  module: string;
  onClose: () => void;
  onConfirm: () => Promise<void>;
}) {
  const id = useId();
  const cancel = useRef<HTMLButtonElement>(null);
  const submitting = useRef(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  // Retain one focusable control while the destructive request is in flight.
  useLayoutEffect(() => { if (busy) cancel.current?.focus(); }, [busy]);
  const close = () => { if (!submitting.current) onClose(); };
  async function confirm() {
    if (submitting.current) return;
    submitting.current = true;
    setBusy(true); setError("");
    try { await onConfirm(); }
    catch (reason) { setError(reason instanceof Error ? reason.message : "删除失败，请重试。"); }
    finally { submitting.current = false; setBusy(false); }
  }
  return <AppDialog className="modal delete-confirmation" role="alertdialog" labelledBy={`${id}-title`} describedBy={`${id}-description ${id}-name`} initialFocus={cancel} onClose={close}>
    <DialogFocusBoundary>
      <div className="modal-header">
        <div className="delete-confirmation-heading"><span className="delete-confirmation-icon"><Trash2 size={22} aria-hidden="true" /></span><h2 id={`${id}-title`}>确认删除这条记录？</h2></div>
        <button type="button" className="icon-button modal-close" aria-label="关闭删除确认" onClick={close} disabled={busy}><X size={18} /></button>
      </div>
      <div className="delete-confirmation-record"><span>{module}</span><strong id={`${id}-name`} title={name}>{name}</strong></div>
      <p id={`${id}-description`} className="delete-confirmation-description">删除后无法撤销，请确认不再需要这条记录。</p>
      {error && <p className="alert error" role="alert">{error}</p>}
      <div className="modal-actions">
        <button ref={cancel} type="button" className="button" aria-disabled={busy || undefined} onClick={close}>取消</button>
        <button type="button" className="button danger" disabled={busy} onClick={() => void confirm()}>{busy ? <LoaderCircle size={16} className="delete-confirmation-spinner" aria-hidden="true" /> : <Trash2 size={16} aria-hidden="true" />}{busy ? "正在删除…" : "确认删除"}</button>
      </div>
    </DialogFocusBoundary>
  </AppDialog>;
}
