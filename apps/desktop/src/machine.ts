import type { AgentLogin, AgentRef, MachineDisk, MachineLogin, MachineState, MachineView, Size } from "./types";

const TAGS: Record<MachineState, string> = {
  working: "working",
  idle: "idle",
  sleeping: "dozing off",
  asleep: "zzz",
  waking: "waking",
  creating: "building",
  missing: "gone",
  unknown: "…",
};

export const stateTag = (s: MachineState) => TAGS[s];

/** Stable key: creating rows have no id yet. */
export const machineKey = (m: MachineView) => m.id || `new:${m.name}`;

export function seedOf(key: string): number {
  let h = 0;
  for (let i = 0; i < key.length; i++) h = (h * 31 + key.charCodeAt(i)) | 0;
  return (h >>> 0) / 4294967296;
}

/** A backend command for one machine, with the arguments it needs beyond the id. */
export type Action = {
  label: string;
  busy: string;
  /** solid button when primary; outline otherwise */
  solid?: boolean;
} & (
  | { cmd: "open_machine"; thread?: string }
  /** brings T3 Code to the front, on no machine in particular */
  | { cmd: "open_t3" }
  | { cmd: "pair_machine" | "link_machine" | "wake_machine" | "sleep_machine" }
  | { cmd: "resize_machine"; size: string }
  /** null = until stopped (auto sleep off), 0 ends it */
  | { cmd: "keep_awake"; minutes: number | null }
  /** discard: delete even while work runs on it */
  | { cmd: "delete_machine"; discard: boolean }
);

/** UI-only ⋯ menu entry: opens the project picker in the details view. */
export const PICK_PROJECT = { kind: "pickProject", label: "Add a project…" } as const;

export type MenuItem = Action | typeof PICK_PROJECT;

/** A browser sign-in on the machine: not a tracked action, it shows as the machine's `login`. */
export type LoginAction = { cmd: "sign_in_agent"; agent: AgentRef } | { cmd: "turn_on_connect" };

export const signInTo = (agent: AgentRef): LoginAction => ({ cmd: "sign_in_agent", agent });
export const TURN_ON_CONNECT: LoginAction = { cmd: "turn_on_connect" };

const LOGIN_STEPS: Record<MachineLogin["step"], string> = {
  waking: "Waking…",
  starting: "Opening sign-in…",
  browser: "Approve in browser…",
  finishing: "Finishing…",
};

export const loginStep = (l: MachineLogin) => LOGIN_STEPS[l.step];

/** Past the browser, the sign-in is put to use and can no longer be cancelled. */
export const canCancelLogin = (l: MachineLogin) => l.step !== "finishing";

export const ACTIONS = {
  pair: { cmd: "open_machine", label: "Add to T3 Code", busy: "Asking T3 Code…", solid: true },
  repair: { cmd: "pair_machine", label: "Add to T3 Code again", busy: "Asking T3 Code…" },
  answer: { cmd: "open_t3", label: "Open T3 Code", busy: "Opening…" },
  link: { cmd: "link_machine", label: "Allow", busy: "Allowing…" },
  wake: { cmd: "wake_machine", label: "Wake now", busy: "Waking…" },
  retry: { cmd: "wake_machine", label: "Try again", busy: "Waking…" },
  sleep: { cmd: "sleep_machine", label: "Sleep now", busy: "Sleeping…" },
  remove: { cmd: "delete_machine", label: "Remove", busy: "Removing…", discard: true },
  del: { cmd: "delete_machine", label: "Delete", busy: "Deleting…", discard: false },
  deleteAnyway: { cmd: "delete_machine", label: "Delete anyway", busy: "Deleting…", discard: true },
} satisfies Record<string, Action>;

/** The one obvious thing to do with a machine right now, if any. */
export function primaryAction(m: MachineView): Action | null {
  switch (m.state) {
    case "working":
    case "idle":
    case "asleep": // wakes by itself when used in T3 Code; opening it lives in the details view
      return m.paired || m.asked ? null : ACTIONS.pair;
    case "missing":
      return ACTIONS.remove;
    default:
      return null; // transitional: the boat + detail line say what's happening
  }
}

/** A line of a machine's connections: what it is, whether it works, and the one thing to do about it. */
export interface Connection {
  key: string;
  label: string;
  /** T3 Code's own name for it, where that differs */
  via?: string;
  /** it works, in a word */
  done?: string;
  /** it doesn't, and t3boat can't change that */
  off?: string;
  working?: string;
  /** its browser sign-in, while one runs */
  login?: MachineLogin;
  /** what to do in T3 Code */
  note?: string;
  error?: string;
  button?: { label: string } & ({ action: Action } | { login: LoginAction });
}

/** All that connects a machine with T3 Code, in the order it comes up. */
export function connections(m: MachineView): Connection[] {
  const { login, link } = m;
  // A disk too full to wake: nothing that needs it awake can work.
  const wakes = !m.stuck;
  // A running sign-in keeps its line even when the list was cleared meanwhile (T3 upgraded during the wake).
  const agents: AgentLogin[] =
    login?.instanceId != null && !m.agents.some((a) => a.instanceId === login.instanceId)
      ? [...m.agents, { instanceId: login.instanceId, name: login.name, signedIn: false, canSignIn: false }]
      : m.agents;
  return [
    {
      key: "t3",
      label: "T3 Code",
      done: m.asked || !m.paired ? undefined : m.connected ? "connected" : "added",
      note: m.asked ? askedNote(m) : undefined,
      button: m.asked
        ? { label: "Ask again", action: ACTIONS.repair }
        : !m.paired
          ? { label: "Add", action: ACTIONS.pair }
          : m.connected
            ? undefined
            : { label: "Add again", action: ACTIONS.repair },
    },
    {
      key: "link",
      label: "Agents on this computer",
      done: link.on ? "allowed" : undefined,
      working: link.working ? ACTIONS.link.busy : undefined,
      error: link.on || link.working ? undefined : (link.error ?? undefined),
      button: link.on || !wakes ? undefined : { label: link.error ? "Try again" : ACTIONS.link.label, action: ACTIONS.link },
    },
    ...agents.map((a): Connection => {
      const offer = a.canSignIn && wakes;
      return {
        key: `agent:${a.instanceId}`,
        label: a.name,
        login: login?.instanceId === a.instanceId ? login : undefined,
        done: a.signedIn ? "signed in" : undefined,
        off: a.signedIn || offer ? undefined : "signed out",
        button: !a.signedIn && offer ? { label: "Sign in", login: signInTo(a) } : undefined,
      };
    }),
    {
      key: "connect",
      label: "Phone and browser",
      via: "T3 Connect",
      login: login?.instanceId === null ? login : undefined,
      done: m.connect ? "on" : undefined,
      off: m.connect || wakes ? undefined : "off",
      button: m.connect || !wakes ? undefined : { label: "Turn on", login: TURN_ON_CONNECT },
    },
  ];
}

/** Which question to say yes to: T3 Code's own names only the address. */
export const askedNote = (m: MachineView) => `T3 Code asks to add ${m.address}. Confirm it there.`;

/** "Disk 72 of 76 GB" */
export const diskText = (d: MachineDisk) => `Disk ${d.usedGb} of ${d.limitGb} GB`;

/** Opens the machine's latest thread in T3 Code, named so the button says where it goes. */
export const openIn = (thread: string | null): Action => ({
  cmd: "open_machine",
  label: thread ? "Open last thread in T3 Code" : "Open T3 Code",
  busy: "Opening…",
  thread: thread ?? undefined,
});

/** "Stay awake for…" choices, in minutes. */
export const STAY_AWAKE = [15, 30, 60, 120] as const;

/** A one-time "stay up at least this long"; 0 stops it early. */
export const keepAwake = (minutes: number): Action => ({
  cmd: "keep_awake",
  label: minutes ? `Stay awake for ${duration(minutes * 60)}` : "Stop staying awake",
  busy: minutes ? "Waking…" : "Stopping…",
  minutes,
});

/** The auto sleep switch: off keeps the machine up until it's turned back on. */
export const autoSleep = (on: boolean): Action => ({
  cmd: "keep_awake",
  label: on ? "Turn on auto sleep" : "Turn off auto sleep",
  busy: on ? "Turning on auto sleep…" : "Turning off auto sleep…",
  minutes: on ? 0 : null,
});

export const resizeTo = (size: string): Action => ({
  cmd: "resize_machine",
  label: `Resize to ${size}`,
  busy: "Resizing…",
  size,
});

/** Secondary actions for the ⋯ menu (delete is always appended by the menu). */
export function menuActions(m: MachineView, sizes: Size[]): MenuItem[] {
  if (!m.id || m.state === "missing") return [];
  const out: MenuItem[] = [];
  if (m.state === "asleep" && !m.stuck) out.push(ACTIONS.wake);
  if (m.state === "working" || m.state === "idle") out.push(ACTIONS.sleep);
  if (!m.stuck) out.push(PICK_PROJECT);
  if (m.paired || m.asked) out.push(ACTIONS.repair);
  sizes.filter((s) => s.id !== m.size).forEach((s) => out.push(resizeTo(s.id)));
  return out;
}

/** Wake or sleep, whichever applies now; null mid-transition. */
export function powerAction(m: MachineView): Action | null {
  if (m.state === "asleep") return m.stuck ? null : ACTIONS.wake;
  if (m.state === "working" || m.state === "idle") return ACTIONS.sleep;
  return null;
}

/** When a resize takes effect, per contract. */
export function resizeHint(m: MachineView): string {
  if (m.state === "asleep") return "Applies on next wake";
  if (m.state === "working" || m.waiting) return "Applies after it next sleeps, never mid-turn";
  if (m.state === "idle") return "Restarts onto the new size now";
  return "Billed only while awake";
}

/** "2h 14m", "2h", "38m", "0m" */
export function duration(secs: number): string {
  const m = Math.floor(secs / 60);
  if (m < 60) return `${m}m`;
  return m % 60 ? `${Math.floor(m / 60)}h ${m % 60}m` : `${m / 60}h`;
}

/** "42s", "4m", "1h 5m"; minutes round up. Matches the backend's `human_secs`. */
export function timeLeft(secs: number): string {
  if (secs < 60) return `${secs}s`;
  const m = Math.ceil(secs / 60);
  return m < 60 ? `${m}m` : `${Math.floor(m / 60)}h ${m % 60}m`;
}

/** "/Users/you/Dev/app" → "~/Dev/app", "C:\\Users\\you\\Dev\\app" → "~\\Dev\\app" */
export const homePath = (path: string) => path.replace(/^(?:\/(?:Users|home)\/[^/]+(?=\/|$)|[A-Za-z]:\\Users\\[^\\]+(?=\\|$))/, "~");

/** The machine has this repository, or is getting it. */
export const hasRepo = (m: MachineView, repoKey: string) => m.projects.some((p) => p.repoKey === repoKey);

/** Up and added to T3 Code, but nothing to work on yet: the last step of setting it up. */
export const needsProject = (m: MachineView) =>
  m.paired && !m.stuck && !m.projects.length && !["creating", "missing"].includes(m.state);

export const shortDate = (unixSecs: number) =>
  new Date(unixSecs * 1000).toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric" });

export const money = (n: number) => `$${n.toFixed(2)}`;
export const hourly = (n: number) => `$${n < 0.1 ? n.toFixed(3) : n.toFixed(2)}/h`;

export const sizeOf = (sizes: Size[], id: string) => sizes.find((s) => s.id === id);

const NAMES = ["skiff", "dinghy", "sloop", "ketch", "yawl", "cutter", "dory", "schooner", "clipper", "catboat", "junk", "brig"];

export function suggestName(taken: string[]): string {
  const used = new Set(taken);
  const free = NAMES.find((n) => !used.has(n));
  if (free) return free;
  for (let i = 2; ; i++) if (!used.has(`skiff-${i}`)) return `skiff-${i}`;
}

export const NAME_RE = /^[a-z0-9][a-z0-9-]{0,31}$/;

export function cleanName(raw: string): string {
  return raw
    .toLowerCase()
    .replace(/[\s_]+/g, "-")
    .replace(/[^a-z0-9-]/g, "")
    .slice(0, 32);
}
