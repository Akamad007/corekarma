import { createRoot } from "react-dom/client";

type Asset = "owner" | "contribution" | "purchased-usd";
type PriceField = "rate" | "budget";
type Draft = { asset: Asset; rate: string; budget: string };
type Issue = { field: PriceField; message: string };

interface Options {
  initial: Draft;
  labels: Partial<Record<Asset, string>>;
  change: (next: Draft) => void;
}

const maxRate = 1_000_000n;
const maxBudget = 9_223_372_036_854_775_807n;

function baseUnits(text: string, maximum: bigint) {
  const value = text.trim();
  if (!/^(?:[0-9]{1,13}(?:\.[0-9]{0,6})?|\.[0-9]{1,6})$/.test(value)) return null;
  const [whole, fraction = ""] = value.split(".");
  const units = BigInt(whole || "0") * 1_000_000n + BigInt(fraction.padEnd(6, "0"));
  return units <= maximum ? units : null;
}

function PriceInput({ field, label, value, issue, disabled, edit }: {
  field: PriceField; label: string; value: string; issue?: Issue; disabled: boolean;
  edit(value: string): void;
}) {
  const id = `builder-${field}`;
  const errorId = `builder-price-${field}-error`;
  const error = issue?.field === field ? issue.message : undefined;
  return <div>
    <label>{label}
      <input id={id} type="text" inputMode="decimal" disabled={disabled}
        placeholder={field === "rate" ? "0.0025" : "2.50"}
        aria-invalid={error ? true : undefined} aria-describedby={`builder-price-help ${errorId}`}
        value={value} onInput={event => edit(event.currentTarget.value)} />
    </label>
    <p id={errorId} className="builder-price-error" aria-live="polite">{error}</p>
  </div>;
}

function SpendingLimits({ draft, labels, issue, changeAsset, edit }: {
  draft: Draft; labels: Options["labels"]; issue?: Issue;
  changeAsset(asset: Asset): void; edit(field: PriceField, value: string): void;
}) {
  const own = draft.asset === "owner";
  const unit = draft.asset === "purchased-usd" ? "USD" : "credits";
  return <>
    <legend>Spending limits</legend>
    <label>Pay with
      <select id="builder-asset" required value={draft.asset} onChange={event => {
        const asset = event.currentTarget.value;
        if (asset === draft.asset) return;
        if (asset === "owner" || asset === "contribution" || asset === "purchased-usd") {
          changeAsset(asset);
        }
      }}>
        {Object.entries(labels).map(([value, name]) => <option key={value} value={value}>{name}</option>)}
      </select>
    </label>
    <div className="builder-price-fields" hidden={own}>
      <p id="builder-price-help" className="subtle">
        {draft.asset === "contribution" && "The 1 credit minimum per job is split across tasks. Only accepted results are charged. "}
        The cap covers all attempts in one run. Use up to six decimal places.
      </p>
      <div className="member-fields">
        <PriceInput field="rate" label={`Maximum CPU rate (${unit} per CPU-second)`}
          value={draft.rate} issue={issue} disabled={own} edit={value => edit("rate", value)} />
        <PriceInput field="budget" label={`Spending cap (${unit})`}
          value={draft.budget} issue={issue} disabled={own} edit={value => edit("budget", value)} />
      </div>
    </div>
  </>;
}

export function mountSpendingLimits(fieldset: HTMLFieldSetElement, options: Options) {
  const root = createRoot(fieldset);
  let draft = options.initial;
  let issue: Issue | undefined;

  function change(next: Draft) {
    draft = next;
    issue = undefined;
    render();
    options.change(next);
  }

  function render() {
    root.render(<SpendingLimits draft={draft} labels={options.labels} issue={issue}
      changeAsset={asset => change({ asset, rate: "", budget: asset === "contribution" ? "1" : "" })}
      edit={(field, value) => change({ ...draft, [field]: value })} />);
  }

  const focus = (field: PriceField) => fieldset.querySelector<HTMLInputElement>(`#builder-${field}`)?.focus();

  function reject(field: PriceField, message: string): never {
    issue = { field, message };
    render();
    focus(field);
    throw Error(message);
  }

  render();
  return {
    read() {
      if (draft.asset === "owner") return { rate: 0n, budget: 0n };
      const rate = baseUnits(draft.rate, maxRate) ??
        reject("rate", "Enter a maximum rate from 0 to 1 with up to six decimal places.");
      const budget = baseUnits(draft.budget, maxBudget) ??
        reject("budget", "Enter a spending cap from 0 to 9223372036854.775807 with up to six decimal places.");
      if (draft.asset === "contribution" && budget < 1_000_000n) {
        reject("budget", "Set a spending cap of at least 1 credit per job.");
      }
      if (budget > BigInt(Number.MAX_SAFE_INTEGER) && !("rawJSON" in JSON && typeof JSON.rawJSON === "function")) {
        reject("budget", "This browser cannot send a spending cap of this size exactly. Use Batch upload or update your browser.");
      }
      return { rate, budget };
    },
    focusBudget: () => focus("budget"),
    rejectBudget: (message: string) => reject("budget", message),
    clearIssue() {
      if (issue) {
        issue = undefined;
        render();
      }
    },
    unmount: () => root.unmount(),
  };
}
