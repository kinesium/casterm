// The list: who waits for the user, then who works, the others, and the sessions with what else is open in them.
import { below, close } from "./below.js";
import { ask, known } from "./link.js";
import { Kept, arrange, folderOf, formOf, glide, icon, keepsKeyboard, lasts, light, make, nameOf, question, since, titleOf } from "./parts.js";
import { field } from "./say.js";

/** An agent goes on, or asks the next question of its form, a moment after it was answered. */
export const GOES_ON = 1600;
const WAITS = ["blocked", "failed", "done"];
/** How many, in the words of the island. */
const COUNTED = { blocked: ["asks", "ask"], failed: ["failed", "failed"], done: ["done", "done"], working: ["at work", "at work"] };

const panesOf = (layout) => (typeof layout === "number" ? [layout] : layout.children.flatMap(panesOf));
/** The terminals of a session, in the order of its tabs. */
export function terminalsOf(session) {
  const ids = session.tabs.flatMap((tab) => panesOf(tab.layout));
  return ids.map((id) => known.state.panes.find((pane) => pane.id === id)).filter((pane) => pane?.content.kind === "terminal");
}
export const sessionOf = (id) => known.state.sessions.find((session) => session.tabs.some((tab) => panesOf(tab.layout).includes(id)));

/** The agents, with their sessions: who waits first, the most urgent and then the longest, then who works, then the rest. */
export function agents() {
  const all = known.state.sessions.flatMap((session) => terminalsOf(session).filter((pane) => pane.agent).map((pane) => ({ pane, session, agent: pane.agent })));
  const of = (...states) => all.filter(({ agent }) => states.includes(agent.state));
  const waiting = of(...WAITS).sort((a, b) => WAITS.indexOf(a.agent.state) - WAITS.indexOf(b.agent.state) || a.agent.since - b.agent.since);
  return { waiting, working: of("working"), idle: of("idle").sort((a, b) => b.agent.since - a.agent.since) };
}

export class Home {
  #open;
  #kept = new Kept();
  #shown = "";
  #isHeld = false;
  #isStale = false;
  /** The pane whose card the page grows out of, or goes back into. */
  opened = null;
  /** Agents that were just answered here, as they were then: until they go on, their questions stay as they are. */
  #answered = new Map();

  constructor(open) {
    this.#open = open;
    this.top = make("header");
    this.list = make("div", { className: "scroll" });
    const start = make("button", { className: "start", onclick: () => this.begin() }, "Start an agent", make("i", {}, icon("plus")));
    this.element = make("section", { className: "home" }, this.top, this.list, make("footer", { className: "dock" }, start));
    // What is under a finger stays there until it is lifted.
    this.list.addEventListener("pointerdown", () => { this.#isHeld = true; });
    const lifted = () => setTimeout(() => {
      this.#isHeld = false;
      if (this.#isStale) this.update();
    }, 80);
    for (const end of ["pointerup", "pointercancel"]) addEventListener(end, lifted);
    // A page that was put away under a finger never hears that it was lifted.
    document.addEventListener("visibilitychange", lifted);
  }

  update() {
    if (!known.state) return;
    this.#isStale = this.#isHeld;
    if (this.#isHeld) return;
    const { waiting, working, idle } = agents();
    const order = [waiting, working, idle].map((group) => group.map(({ pane }) => pane.id)).join("|");
    const moves = this.#shown && this.#shown !== order && this.element.isConnected;
    this.#shown = order;
    if (moves) glide(() => this.paint());
    else this.paint();
  }

  paint() {
    if (!known.state) return;
    const { waiting, working, idle } = agents();
    this.#kept.keepOnly(new Set([...waiting, ...working, ...idle].map(({ pane }) => pane.id).concat("top", "sessions", "work", "idle")));
    const title = (name, textContent) => this.#kept.get(name, textContent, () => make("h2", { textContent }));
    const all = [...waiting, ...working, ...idle];
    const counts = Object.entries(COUNTED).map(([state, words]) => {
      const count = all.filter(({ agent }) => agent.state === state).length;
      return count && `${count} ${words[count === 1 ? 0 : 1]}`;
    });
    const states = all.map(({ agent }) => agent.state);
    const says = counts.filter(Boolean).join(", ") || (all.length ? "All quiet" : "No agents");
    arrange(this.top, [this.#kept.get("top", [states, says], () => make("div", { className: "rest" }, make("span", { className: "lights" }, states.map(light)), says))]);
    arrange(this.list, [
      ...waiting.map((it) => {
        const before = !it.agent.ask && this.#answered.get(it.pane.id);
        return before ? this.#card(before, this.#asks, before.from) : this.#card(it, it.agent.ask ? this.#asks : this.#says);
      }),
      ...(working.length ? [title("work", "At work"), ...working.map((it) => this.#works(it))] : []),
      ...(idle.length ? [title("idle", "Idle"), ...idle.map((it) => this.#card(it, this.#rests))] : []),
      this.#sessions(),
    ]);
  }

  #card(it, draw, from = [it.agent, known.glances.get(it.pane.id)]) {
    const { pane, session } = it;
    const card = this.#kept.get(pane.id, [draw.name, titleOf(pane, session), session.name, from], () => {
      const made = draw.call(this, it);
      made.onclick = () => this.#open(pane.id);
      return made;
    });
    card.style.setProperty("view-transition-name", pane.id === this.opened ? "open" : `pane-${pane.id}`);
    return card;
  }

  #who({ agent, session }) {
    return make("div", { className: "who" }, light(agent.state), make("b", { textContent: session.name }), make("span", { textContent: nameOf(agent) }), since(agent.since));
  }

  #asks(it) {
    const { pane, agent } = it, give = async (answer) => {
      this.#answered.set(pane.id, { ...it, from: [agent, known.glances.get(pane.id)] });
      setTimeout(() => {
        this.#answered.delete(pane.id);
        this.update();
      }, GOES_ON);
      const given = await ask("reply", { pane: pane.id, answer });
      if (given.error) this.#answered.delete(pane.id);
      return given;
    };
    return make("article", { className: "card blocked question" }, this.#who(it), question(agent.ask, formOf(agent.ask, known.glances.get(pane.id)?.asks), give));
  }

  #says(it) {
    const { pane, agent, session } = it;
    const said = agent.state === "blocked" ? "It asks something that has to be answered in its terminal." : known.glances.get(pane.id)?.said;
    const words = agent.state === "blocked" ? agent.message ?? titleOf(pane, session) : titleOf(pane, session);
    return make("button", { className: `card ${agent.state}` }, this.#who(it), make("h3", { textContent: words }), said && make("p", { textContent: said }));
  }

  #works(it) {
    const { pane, session, agent } = it;
    // What it does changes all the time, and only that is written anew.
    const card = this.#card(it, function works() {
      const does = make("span");
      return Object.assign(make("button", { className: "card slim" }, make("h3", { textContent: titleOf(pane, session) }),
        make("div", { className: "now" }, light("working"), make("b", { textContent: session.name }), does, since(agent.since, lasts))), { does });
    }, agent.since);
    const words = known.glances.get(pane.id)?.does ?? "Thinking";
    if (card.does.textContent !== words) card.does.textContent = words;
    return card;
  }

  #rests({ pane, session, agent }) {
    return make("button", { className: "card slim" }, make("h3", { textContent: titleOf(pane, session) }),
      make("div", { className: "now" }, light("idle"), make("b", { textContent: session.name }), make("span", { textContent: nameOf(agent) }), since(agent.since)));
  }

  #sessions() {
    const { sessions } = known.state;
    const has = sessions.map((session) => [session.id, session.name, terminalsOf(session).some(({ exited }) => exited)]);
    return this.#kept.get("sessions", has, () => make("div", {},
      make("h2", { textContent: "Sessions" }),
      make("div", { className: "chips" }, has.map(([id, name, failed]) => make("button", { className: "chip", onclick: () => this.#session(id) }, name, failed && light("failed"))))));
  }

  /** What is open in a session, and what can be opened there. */
  #session(id) {
    const session = known.state.sessions.find((session) => session.id === id);
    if (!session) return;
    const row = (words, note, act) => make("button", { onclick: act }, make("span", { textContent: words }), note && make("em", { textContent: note }));
    const go = (pane) => {
      close();
      this.#open(pane);
    };
    const panes = terminalsOf(session).map((pane) => {
      const { agent, exited } = pane;
      const note = agent ? nameOf(agent) : exited != null ? (exited ? `ended with ${exited}` : "ended") : pane.cwd === session.root ? "" : folderOf(pane.cwd);
      return row(titleOf(pane, session), note, () => go(pane.id));
    });
    const terminal = async () => {
      const { result, error } = await ask("new-tab", { session: id, background: true });
      error ? below(session.name, error) : go(result.pane);
    };
    const root = session.root.replace(/^\/Users\/[^/]+/, "~");
    below(session.name, session.branch ? `${root}, on ${session.branch}` : root,
      make("div", { className: "rows" }, panes, row("New terminal", "", terminal), row("Start an agent here", "", () => this.begin(id))));
  }

  /** Asks what a new agent should do, and where. */
  begin(where) {
    const { sessions } = known.state ?? { sessions: [] };
    // Where the user last was, as a project is worked on for a while.
    const last = Number(localStorage.getItem("session"));
    let chosen = [where, last, sessions[0]?.id].find((id) => sessions.some((session) => session.id === id));
    const chips = sessions.map(({ id, name }) => make("button", { className: "chip", textContent: name, onpointerdown: keepsKeyboard, onclick: () => choose(id) }));
    const choose = (id) => {
      chosen = id;
      sessions.forEach((session, at) => chips[at].classList.toggle("on", session.id === id));
    };
    const say = field({
      name: "new", placeholder: "What should it do?",
      send: async (prompt) => {
        const session = sessions.find((session) => session.id === chosen);
        const { result, error, isLost } = await ask("new-agent", { prompt, cwd: session?.root, background: true });
        if (error) {
          below(isLost ? "It may have started" : "It did not start", isLost ? "The connection was lost before Casterm answered. Look at the list first." : error, say);
          return false;
        }
        localStorage.setItem("session", chosen);
        close();
        this.#open(result.pane, prompt);
        return true;
      },
    });
    choose(chosen);
    below("Start an agent in", "", make("div", { className: "slide" }, chips), say);
    chips[sessions.findIndex((session) => session.id === chosen)]?.scrollIntoView({ inline: "center", block: "nearest" });
    // Within the tap, or the phone does not open its keyboard.
    say.text.focus({ preventScroll: true });
  }
}
