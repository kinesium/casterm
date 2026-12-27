// One pane on the whole phone: an agent's conversation, or a terminal, with what is asked or can be said below it.
import { GOES_ON, agents, sessionOf } from "./home.js";
import { ask, known } from "./link.js";
import { formOf, icon, keepsKeyboard, light, make, nameOf, question, titleOf } from "./parts.js";
import { field } from "./say.js";
import { Screen } from "./screen.js";
import { Talk } from "./talk.js";

/** The keys a phone's keyboard lacks, by how Casterm calls them. */
const KEYS = [["esc", "Escape"], ["tab", "Tab"], ["^C", "Ctrl+C"], ["↑", "Up"], ["↓", "Down"], ["←", "Left"], ["→", "Right"], ["↵", "Enter"],
  ["⇧tab", "Shift+Tab"], ["^D", "Ctrl+D"], ["^R", "Ctrl+R"], ["^Z", "Ctrl+Z"], ["pg↑", "PageUp"], ["pg↓", "PageDown"]];
/** A key that is held goes on after this long, and then so often. */
const HELD = 400, AGAIN = 90;
/** An agent that was just started has this long to say where its conversation is. */
const STARTS = 12000;

/** Whether an agent's conversation can be read: it told its file with how it is resumed, as `file_of` in the daemon says. */
const talks = ({ agent }) => !!agent?.resume?.[agent.resume.indexOf("--session") + 1]?.endsWith(".jsonl");

export class Page {
  #view = null;
  /** What the user chose to look at, if they did. */
  #wants = null;
  #file = "";
  #answeredAt = 0;
  /** What the parts of the page were made of, so that only what changes is made anew. */
  #made = {};
  #wasThere = false;
  #isClosed = false;

  /** `said` is what an agent that has just been started was told. */
  constructor(id, { leave, said }) {
    this.id = id;
    this.said = said;
    this.openedAt = Date.now();
    this.title = make("div", { className: "title" });
    this.news = make("i", { hidden: true });
    this.turn = make("button", { className: "round", hidden: true, onclick: () => this.#turn() });
    this.holds = make("div", { className: "holds" });
    this.asks = make("div", { className: "asks blocked question", hidden: true });
    this.keys = this.#keys();
    this.dock = make("div", { className: "dock" });
    const back = make("button", { className: "round", label: "Back", onclick: leave }, icon("back"), this.news);
    this.element = make("section", { className: "pane", style: { "view-transition-name": "open" } },
      make("header", {}, back, this.title, this.turn), this.holds, make("footer", {}, this.asks, this.keys, this.dock));
    if (said) this.#show("talk", said);
    this.update();
  }

  get pane() {
    return known.state?.panes.find((pane) => pane.id === this.id);
  }
  /** Whether it was closed, or never came: one that was just opened may be in the next state only. */
  get isGone() {
    return !this.pane && (this.#wasThere || Date.now() - this.openedAt > STARTS);
  }

  update() {
    const { pane } = this;
    if (!pane || this.#isClosed) return;
    this.#wasThere = true;
    const { agent } = pane, session = sessionOf(this.id), can = talks(pane);
    const isStarting = !can && !!this.said && Date.now() - this.openedAt < STARTS;
    // An agent that goes on in another session has another file.
    const file = agent?.resume?.join(" ") ?? "", isOther = this.#file && file && file !== this.#file;
    if (file) this.#file = file;
    if (!isStarting) this.#show(can ? this.#wants ?? "talk" : "screen", "", isOther && can);

    const at = [agent && nameOf(agent), session?.name, session?.branch].filter(Boolean).join(" · ");
    this.#make("title", [isStarting ? this.said : titleOf(pane, session), at, agent?.state], ([title]) => this.title.replaceChildren(
      make("b", { textContent: title }), make("small", {}, agent && light(agent.state), make("span", { textContent: at }))));
    this.turn.hidden = !can;
    const other = agents().waiting.find((it) => it.pane.id !== this.id)?.agent.state;
    this.news.hidden = !other;
    this.news.className = `light news ${other ?? ""}`;
    this.#view.update?.(agent);
    this.#below(pane);
    // It cannot be told anything before it is there.
    if (isStarting) this.dock.hidden = true;
  }
  #make(name, from, make) {
    const as = JSON.stringify(from);
    if (this.#made[name] !== as) make(from);
    this.#made[name] = as;
  }

  #show(as, said, isOther) {
    if (this.#view && !isOther && as === (this.#view instanceof Talk ? "talk" : "screen")) return;
    this.#view?.close();
    this.#view = as === "talk" ? new Talk(this.id) : new Screen(this.id);
    if (as === "screen") this.#view.onwhole = () => this.update();
    this.element.classList.toggle("shows", as === "screen");
    this.holds.replaceChildren(this.#view.element);
    if (said) this.#view.say(said);
    this.turn.classList.toggle("on", as === "screen");
    this.turn.setAttribute("aria-label", as === "screen" ? "The conversation" : "Its terminal");
    this.turn.replaceChildren(icon(as === "screen" ? "words" : "screen"));
  }
  #turn() {
    this.#wants = this.#view instanceof Talk ? "screen" : "talk";
    this.update();
  }

  /** What is below: the agent's question, the keys for a terminal, and the field to write in. */
  #below(pane) {
    const { agent } = pane, isScreen = this.#view instanceof Screen, form = formOf(agent?.ask, known.glances.get(this.id)?.asks);
    const waits = agent?.state === "blocked" && !agent.ask;
    if (waits && Date.now() - this.#answeredAt < GOES_ON) return void setTimeout(() => this.update(), GOES_ON);
    this.#make("asks", [agent?.ask, form, isScreen, waits], () => this.asks.replaceChildren(...this.#question(agent, form, isScreen, waits)));
    this.asks.hidden = !agent?.ask && !(waits && !isScreen);
    this.keys.hidden = !isScreen;
    // A program that has the whole screen takes each key by itself, but an agent has a field of its own there.
    const isDirect = isScreen && !agent && this.#view.isWhole;
    this.#make("say", [isDirect, agent && nameOf(agent), !!form], () => {
      const before = this.say, isTyping = this.dock.contains(document.activeElement);
      this.say = isDirect ? this.#direct() : this.#field(agent, !!form);
      this.dock.append(this.say);
      // From one field to the other the keyboard stays, if the first is still there as the second gets it.
      if (isTyping) this.say.querySelector("textarea").focus({ preventScroll: true });
      before?.remove();
    });
    this.dock.hidden = !!agent?.ask && !form || waits && !isScreen;
    this.say.look?.();
  }

  #question(agent, form, isScreen, waits) {
    if (waits) return [make("h4", { textContent: agent.message ?? "It asks something" }), make("div", { className: "answers" }, make("button", { onclick: () => this.#turn() }, make("b", { textContent: "Answer in its terminal" })))];
    if (!agent?.ask) return [];
    const give = async (answer) => {
      const given = await ask("reply", { pane: this.id, answer });
      if (!given.error) this.#answeredAt = Date.now();
      return given;
    };
    const go = form?.several && make("button", { className: "go", onclick: () => ask("press", { pane: this.id, keys: ["Enter"] }) }, make("b", { textContent: "Go on" }));
    return [...question(agent.ask, form, give, { isWhole: !isScreen }), go].filter(Boolean);
  }

  #field(agent, isForm) {
    return field({
      name: this.id,
      placeholder: isForm ? "Or in your own words" : agent ? `Reply to ${nameOf(agent)}` : "Type a command",
      isCommand: !agent,
      stops: () => !isForm && this.pane?.agent?.state === "working",
      stop: () => ask("press", { pane: this.id, keys: ["Escape"] }),
      send: async (text) => {
        const taken = !isForm && this.#view instanceof Talk ? this.#view.say(text) : null;
        // As a paste, so lines in it are not entered one by one.
        const { error } = await ask("send", { pane: this.id, text, enter: true });
        if (error) taken?.();
        return !error;
      },
    });
  }

  /** A field whose every letter goes to the program at once. It always holds one that is not seen, for ⌫ to take away. */
  #direct() {
    const NOTHING = "\u200b", text = make("textarea", { rows: 1, value: NOTHING, autocapitalize: "none", spellcheck: false, label: "Keys go straight to the program" });
    text.setAttribute("autocorrect", "off");
    text.oninput = () => {
      const typed = text.value.replaceAll(NOTHING, "");
      if (typed) this.#view.type(typed.replaceAll("\n", "\r"));
      else if (!text.value) ask("press", { pane: this.id, keys: ["Backspace"] });
      text.value = NOTHING;
      text.setSelectionRange(1, 1);
    };
    return make("div", { className: "say direct" }, text, make("span", { textContent: "Each key goes straight to it" }));
  }

  #keys() {
    const press = (key) => ask("press", { pane: this.id, keys: [key] });
    return make("div", { className: "keys", hidden: true }, KEYS.map(([words, key]) => {
      let held = 0;
      const over = () => clearInterval(held);
      return make("button", {
        textContent: words, label: key,
        onpointerdown: (event) => {
          keepsKeyboard(event);
          if (/^(Up|Down|Left|Right)$/.test(key)) held = setTimeout(() => { held = setInterval(() => press(key), AGAIN); }, HELD);
        },
        onpointerup: over, onpointercancel: over, onpointerleave: over,
        onclick: () => press(key),
      });
    }));
  }

  /** There is a connection again. */
  back() {
    this.#view?.connect();
  }
  looks() {
    this.#view?.looks();
  }
  close() {
    this.#isClosed = true;
    this.#view?.close();
  }
}
