import { Circle } from "lucide-react";

export function PreferenceToggle({ label, checked, disabled, busy, onChange }: { label: string; checked: boolean; disabled?: boolean; busy?: boolean; onChange: (enabled: boolean) => void }) {
  return <span className="preference-switch"><input type="checkbox" role="switch" aria-label={label} checked={checked}
    aria-busy={busy || undefined} disabled={disabled || busy} onChange={(event) => onChange(event.target.checked)} /><Circle fill="currentColor" aria-hidden="true" />
    {busy && <span className="preference-switch-progress" aria-hidden="true" />}</span>;
}
