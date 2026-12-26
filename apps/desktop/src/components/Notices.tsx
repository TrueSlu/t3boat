import type { UiState } from "../types";

interface Props {
  state: UiState;
  onOpenT3: () => void;
  onRemoved: (address: string) => void;
}

/** What only the user can settle, about T3 Code rather than one machine; on top of the list. */
export function Notices({ state, onOpenT3, onRemoved }: Props) {
  const { t3, leftInT3 } = state;
  if (!t3.broken.length && !leftInT3.length) return null;
  return (
    <ul className="notices">
      {t3.broken.length ? (
        <li className="notice is-danger" role="alert">
          <span className="notice-title">t3boat needs an update</span>
          <span className="notice-text">
            T3 Code {t3.version} changed. t3boat can't read: {t3.broken.join(", ")}.
          </span>
        </li>
      ) : null}
      {leftInT3.map((x) => (
        <li key={x.address} className="notice">
          <span className="notice-title">{x.name} is still in T3 Code</span>
          <span className="notice-text">Remove {x.address} there: Settings → Environments</span>
          <span className="notice-actions">
            <button className="btn btn-link" onClick={onOpenT3}>
              Open T3 Code
            </button>
            <button className="btn btn-link" onClick={() => onRemoved(x.address)}>
              Done
            </button>
          </span>
        </li>
      ))}
    </ul>
  );
}
