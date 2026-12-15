import { useState } from "react";
import { useCombobox } from "downshift";
import { ChevronDown } from "lucide-react";

type Props = {
  label: string;
  options: string[];
  value?: string;
  defaultValue?: string;
  onChange?: (value: string) => void;
  name?: string;
  placeholder?: string;
  required?: boolean;
  pattern?: string;
};

export function ChoiceInput({ label, options, value, defaultValue = "", onChange, ...input }: Props) {
  const [local, setLocal] = useState(defaultValue);
  const { isOpen, highlightedIndex, getLabelProps, getInputProps, getToggleButtonProps, getMenuProps, getItemProps } =
    useCombobox({
      items: options,
      inputValue: value ?? local,
      onInputValueChange: ({ inputValue }) => {
        if (value === undefined) setLocal(inputValue);
        onChange?.(inputValue);
      },
      stateReducer: (_, { type, changes }) =>
        type === useCombobox.stateChangeTypes.InputChange
          ? { ...changes, selectedItem: null, isOpen: false, highlightedIndex: -1 }
          : changes,
    });
  return (
    <div className="choice-field">
      <label {...getLabelProps()}>{label}</label>
      <div className="choice-control">
        <input {...getInputProps(input)} />
        {options.length > 0 && (
          <button {...getToggleButtonProps({ type: "button", "aria-label": `选择${label}` })} className="icon-button">
            <ChevronDown size={17} aria-hidden="true" />
          </button>
        )}
      </div>
      <ul {...getMenuProps({ "aria-label": `${label}选项` })} className="choice-menu" hidden={!isOpen || !options.length}>
        {isOpen && options.map((item, index) => (
          <li key={item} {...getItemProps({ item, index })} className={highlightedIndex === index ? "is-highlighted" : undefined}>
            {item}
          </li>
        ))}
      </ul>
    </div>
  );
}
