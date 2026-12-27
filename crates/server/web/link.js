// The connection to Casterm: how this phone gets in, what it hears and what it asks. It goes on by itself after a loss.

const HOW = "In Casterm, press ⌘K, choose Remote control from your phone, and scan its code.";
// Tailscale's addresses begin with 100.64 to 100.127.
const SILENT = /^100\.(6[4-9]|[7-9]\d|1[01]\d|12[0-7])\./.test(location.hostname)
  ? "Your Mac does not answer. It may be asleep, or Tailscale is off, there or on this phone."
  : "Your Mac does not answer. It may be asleep, or this phone is in another network.";
/** A connection that comes back within this time was never missed. */
const MISSED_AFTER = 700;

/** Casterm's state, and by its pane what each agent said last and does now. */
export const known = { state: null, glances: new Map() };
/** What the page does as it hears something: `state`, `glance`, `away` with why there is nothing, and `back`. */
export const on = {};

export const socketTo = (path) =>
  new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/casterm/${path}`);

let control = null;
/** Which version of the page Casterm has, as it said when this one was loaded. */
let version = "";
/** When something was last heard from Casterm, on any of its sockets, or a connection last begun; and since when there is none. */
let heard = 0, lostAt = Date.now();
export const hears = () => { heard = Date.now(); };
export const isLost = () => !!lostAt;
/** What waits for an answer, by the number it was asked under. */
const asked = new Map();
let last = 0;

/**
 * Gives the key that came with the link for a cookie, which no script can read and which goes along to the home screen.
 * Without one it only has the cookie last from today on.
 */
async function pair(key = "") {
  const { ok } = await fetch("casterm/pair", { method: "POST", body: key });
  return ok;
}

/** Asks Casterm for something, and has what it answers, or an error. Of what `isLost`, nobody knows whether it was done. */
export function ask(method, params) {
  if (control?.readyState !== WebSocket.OPEN) return Promise.resolve({ error: "There is no connection to your Mac" });
  control.send(JSON.stringify({ id: ++last, method, params }));
  return new Promise((done) => asked.set(last, done));
}

function connect() {
  const before = control, socket = socketTo("control");
  control = socket;
  before?.close();
  asked.forEach((done) => done({ error: "The connection was lost", isLost: true }));
  asked.clear();
  hears();
  socket.onopen = () => {
    ask("subscribe", { window: false });
    pair().catch(() => {});
  };
  socket.onmessage = ({ data }) => {
    hears();
    const told = JSON.parse(data);
    if (told.id) {
      asked.get(told.id)?.(told);
      asked.delete(told.id);
    } else if (told.page) {
      // Casterm was upgraded meanwhile. What was being written is there again, and the pane that was open.
      if (version && version !== told.page) location.reload();
      version = told.page;
    } else if (told.glance) {
      known.glances.set(told.pane, told.glance);
      on.glance(told.pane);
    } else if (told.event?.type === "state") {
      const before = known.state;
      known.state = told.event.data;
      if (lostAt) {
        lostAt = 0;
        isNew = false;
        on.back();
      }
      on.state(before);
    }
  };
  socket.onclose = ({ code }) => {
    if (control !== socket) return;
    if (code === 4001) return refuse();
    lose();
    setTimeout(() => control === socket && connect(), 1500);
  };
}

function lose() {
  lostAt ||= Date.now();
  const since = Date.now() - lostAt;
  if (since > 6000) on.away(SILENT);
  else if (since > MISSED_AFTER) on.away("Connecting…");
  else setTimeout(() => lostAt && lose(), MISSED_AFTER);
}

/** Casterm does not let this device in: it has another code by now, is somewhere else, or remote control is off. */
function refuse() {
  control = known.state = null;
  const why = isNew
    ? "This browser keeps no cookie for Casterm, by which it would know this phone. Allow cookies, and scan the code again."
    : `Casterm does not let this phone in. ${HOW}${navigator.standalone ? " Then add its page to your home screen again." : ""}`;
  on.away(why, true);
}

// A connection to a Mac that fell asleep, or from a phone that changed its network, looks open for minutes.
setInterval(() => {
  if (!control || document.hidden) return;
  const quiet = Date.now() - heard;
  if (quiet > 4000) ask("protocol");
  if (quiet > 10000) connect();
  if (lostAt || quiet > 10000) lose();
}, 1000);
document.addEventListener("visibilitychange", () => {
  if (document.hidden || !control) return;
  // The daemon gives up a phone that was put away for half a minute. Any other connection has 3 seconds to answer.
  if (Date.now() - heard < 25000) heard = Date.now() - 7000;
  ask("protocol");
});

/** Whether the code of the link was taken just now. */
let isNew = false;
export async function begin() {
  // The key is in the link once, after the #, which no browser sends. A new code may be opened in the page of an old one.
  addEventListener("hashchange", () => location.reload());
  const key = location.hash.slice(1);
  if (key) {
    try {
      isNew = await pair(key);
    } catch {
      lose();
      return setTimeout(begin, 1500);
    }
    history.replaceState(null, "", location.pathname);
    if (!isNew) return on.away(`This code is no longer valid. ${HOW}`, true);
  }
  connect();
}
