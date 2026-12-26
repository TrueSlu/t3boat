import type { MachineView } from "../types";
import { canCancelLogin, connections, loginStep, type Action, type Connection, type LoginAction } from "../machine";
import { AgentName } from "./AgentLogos";
import { Dots } from "./common";
import { Icon } from "./Icons";

interface Props {
  m: MachineView;
  /** a tracked action runs for this machine */
  busy: boolean;
  onAction: (a: Action) => void;
  onLogin: (l: LoginAction) => void;
  onCancelLogin: () => void;
}

export function Connections({ m, busy, onAction, onLogin, onCancelLogin }: Props) {
  // one sign-in at a time per machine
  const blocked = (b: NonNullable<Connection["button"]>) => busy || ("login" in b && !!m.login);
  const run = (b: NonNullable<Connection["button"]>) => ("login" in b ? onLogin(b.login) : onAction(b.action));
  return (
    <ul className="lines">
      {connections(m).map((c) => (
        <li key={c.key} className="line connection">
          <span className="line-main">
            <AgentName name={c.label} />
            {c.via && !c.login ? <span className="caption connection-via">{c.via}</span> : null}
          </span>
          <Status c={c} onCancelLogin={onCancelLogin} />
          {c.button && !c.login && !c.working ? (
            <button
              className={`btn ${c.done ? "btn-link" : "btn-sm btn-outline"}`}
              disabled={blocked(c.button)}
              onClick={() => c.button && run(c.button)}
            >
              {c.button.label}
            </button>
          ) : null}
          {c.note ? <span className="connection-note">{c.note}</span> : null}
          {c.error ? (
            <span className="connection-note is-danger" role="alert">
              {c.error}
            </span>
          ) : null}
        </li>
      ))}
    </ul>
  );
}

function Status({ c, onCancelLogin }: { c: Connection; onCancelLogin: () => void }) {
  if (c.login) {
    return (
      <span className="line-status caption">
        <Dots /> <span className="line-status-text">{loginStep(c.login)}</span>
        {/* a way out: it can wait on a browser tab that was left */}
        {canCancelLogin(c.login) ? (
          <button className="btn btn-link" onClick={onCancelLogin}>
            Cancel
          </button>
        ) : null}
      </span>
    );
  }
  if (c.working) {
    return (
      <span className="line-status caption">
        <Dots /> {c.working}
      </span>
    );
  }
  if (c.done) {
    return (
      <span className="line-ok">
        <Icon name="check" size={10} /> {c.done}
      </span>
    );
  }
  return c.off ? <span className="caption">{c.off}</span> : null;
}
