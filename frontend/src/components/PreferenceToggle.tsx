import { Circle } from "lucide-react";

export function PreferenceToggle({ label, checked, disabled, onChange }: { label: string; checked: boolean; disabled?: boolean; onChange: (enabled: boolean) => void }) {
  return <span className="preference-switch"><input type="checkbox" role="switch" aria-label={label} checked={checked}
    disabled={disabled} onChange={(event) => onChange(event.target.checked)} /><Circle fill="currentColor" aria-hidden="true" /></span>;
}
