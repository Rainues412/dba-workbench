import { useEffect, useRef, useState, type CSSProperties } from "react";
import { CopyFeedbackButton } from "./CopyFeedbackButton";

export function TaskDescription({ value }: { value: string }) {
  const trigger = useRef<HTMLElement>(null);
  const panel = useRef<HTMLSpanElement>(null);
  const [position, setPosition] = useState<CSSProperties>();
  const [failed, setFailed] = useState(false);

  function open() {
    const rect = trigger.current!.getBoundingClientRect();
    const below = window.innerHeight - rect.bottom;
    const above = below < 240 && rect.top > below;
    setFailed(false);
    setPosition({
      left: Math.max(8, Math.min(rect.left, window.innerWidth - 488)),
      ...(above ? { bottom: window.innerHeight - rect.top } : { top: rect.bottom }),
      maxHeight: Math.min(360, (above ? rect.top : below) - 8),
    });
  }

  useEffect(() => {
    if (!position) return;
    function dismiss(event: Event) {
      if (event.target instanceof Node && panel.current?.contains(event.target)) return;
      setPosition(undefined);
    }
    function escape(event: KeyboardEvent) {
      if (event.key !== "Escape") return;
      if (panel.current?.contains(document.activeElement)) trigger.current?.focus();
      setPosition(undefined);
    }
    window.addEventListener("keydown", escape);
    window.addEventListener("resize", dismiss);
    window.addEventListener("scroll", dismiss, true);
    return () => {
      window.removeEventListener("keydown", escape);
      window.removeEventListener("resize", dismiss);
      window.removeEventListener("scroll", dismiss, true);
    };
  }, [position]);

  return <span className="task-description" onMouseEnter={open}
    onMouseLeave={event => { if (!event.buttons) setPosition(undefined); }}
    onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget)) setPosition(undefined); }}>
    <small ref={trigger} tabIndex={0} onFocus={open} onClick={open}
      onKeyDown={event => { if (event.key === "Enter") open(); }}>{value}</small>
    {position && <span ref={panel} className="task-description-panel" style={position}>
      <span className="task-description-text">{value}</span>
      <CopyFeedbackButton value={value} label="复制" accessibleLabel="复制任务说明" className="record-copy-path"
        onCopied={() => setFailed(false)} onError={() => setFailed(true)} />
      {failed && <span role="alert">复制失败，请重试或选中文字手动复制</span>}
    </span>}
  </span>;
}
