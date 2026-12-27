// A conversation with an agent: what was said, and what the agent did in between, folded once it is done.
import { below } from "./below.js";
import { hears, isLost, socketTo } from "./link.js";
import { Kept, arrange, icon, lasting, lasts, light, make, since, upper } from "./parts.js";

/** As near to the end as whoever reads along is. */
const NEAR = 90;
const isStep = (part) => !!part.step;
const isRun = (part) => part.step?.kind === "run";

/** The turns of a conversation: what the user said or whatever else began each, and what the agent did and said then. */
function turnsOf(parts) {
  const turns = [];
  let turn = null;
  const begin = (opens) => turns.push(turn = { opens, parts: [], isOver: false });
  for (const part of parts) {
    if (part.you != null || part.asked) begin(part);
    // What is asked now is asked below the conversation.
    else if (part.asks) begin(null);
    else if (part.note != null && (!turn || turn.isOver)) begin(part);
    else {
      if (!turn || turn.isOver) begin(null);
      turn.parts.push(part);
      turn.isOver = !!part.ends;
    }
  }
  return turns;
}

/**
 * What a conversation shows. A turn is what the user said, one line for all the agent did, and its answer. Of the last
 * one, if the user followed it as it went, there is every word of the agent's and a line for the steps between two,
 * without those that still go on: what the agent does now is said below.
 */
export function blocksOf(parts, isFollowed, isWorking) {
  const blocks = [], turns = turnsOf(parts);
  const show = (part) => blocks.push({ name: part.id, parts: [part] });
  const fold = (steps) => steps.length && blocks.push({ name: `fold ${steps[0].id}`, parts: steps, isFold: true });
  for (const { opens, parts } of turns) {
    if (opens) show(opens);
    if (!isFollowed || parts !== turns.at(-1).parts) {
      const answer = parts.findLastIndex(isStep) + 1;
      fold(parts.slice(0, answer));
      parts.slice(answer).forEach(show);
      continue;
    }
    let steps = [];
    for (const part of parts) {
      if (isStep(part)) {
        if (part.step.over || !isWorking) steps.push(part);
      } else {
        fold(steps);
        steps = [];
        show(part);
      }
    }
    fold(steps);
  }
  return blocks;
}

const counted = (count, one, more = `${one}s`) => `${count} ${count === 1 ? one : more}`;

/** All the steps of a line in a few words, and what they changed. */
function summed(parts) {
  const steps = parts.filter(isStep).map((part) => part.step), changed = steps.filter((step) => step.kind === "change");
  const files = new Set(changed.map((step) => `${step.within}/${step.what}`));
  const words = [], isLong = parts.length > steps.length || steps.length > 12;
  if (isLong) words.push(counted(steps.length, "step"));
  else {
    const read = steps.filter((step) => step.did === "Read").length, ran = steps.filter((step) => step.kind === "run").length;
    if (read) words.push(`read ${counted(read, "file")}`);
    if (ran) words.push(`ran ${ran === 1 ? "a command" : `${ran} commands`}`);
  }
  if (files.size) words.push(files.size === 1 ? `changed ${changed[0].what}` : `changed ${files.size} files`);
  const others = steps.filter((step) => step.kind === "look" && step.did !== "Read");
  if (others.length && !isLong) words.push(others.length === 1 ? `${others[0].did.toLowerCase()} ${others[0].what}` : `looked ${others.length} times`);
  return [make("span", { textContent: upper(words.join(", ")) }), changed.length > 0 && make("em", {}, changes(changed))];
}
/** Lines that are new and that are gone. */
function changes(steps) {
  const sum = (key) => steps.reduce((all, step) => all + (step[key] ?? 0), 0), [added, removed] = [sum("added"), sum("removed")];
  return [added > 0 && make("b", { className: "plus", textContent: `+${added}` }), added > 0 && removed > 0 && " ", removed > 0 && make("b", { className: "minus", textContent: `−${removed}` })];
}

export class Talk {
  parts = [];
  #at = new Map();
  #earlier = 0;
  #kept = new Kept();
  #open = new Set();
  /** What the user said that the agent has not taken yet. */
  #said = [];
  #socket = null;
  #isOver = false;
  #isRead = false;
  /** Whether the agent worked while the user was here, so its turn does not fold under their eyes. */
  #isFollowed = false;
  #waits = new Map();

  constructor(id) {
    this.id = id;
    this.does = make("span");
    this.live = make("div", { className: "live" }, light("working"), this.does);
    this.words = make("div", { className: "talk" });
    this.body = make("div", { className: "scroll" }, this.words);
    this.down = make("button", { className: "round down", label: "To the end", hidden: true, onclick: () => this.#toEnd("smooth") }, icon("down"));
    this.element = make("div", { className: "holds" }, this.body, this.down);
    this.body.onscroll = () => { this.down.hidden = this.#left() < this.body.clientHeight * 0.7; };
    this.words.onclick = (event) => this.#follow(event);
    this.connect();
  }

  // ---- What it hears ----

  connect() {
    if (this.#isOver) return;
    const before = this.#socket, socket = socketTo(`talk/${this.id}`);
    this.#socket = socket;
    before?.close();
    socket.onopen = () => this.looks();
    socket.onmessage = ({ data }) => {
      hears();
      this.#take(JSON.parse(data));
    };
    // The state says when the agent itself is gone. The link says when there is a connection again.
    socket.onclose = () => setTimeout(() => this.#socket === socket && !isLost() && this.connect(), 1500);
  }

  close() {
    this.#isOver = true;
    this.#socket?.close();
  }

  #ask(wish) {
    if (this.#socket?.readyState === WebSocket.OPEN) this.#socket.send(JSON.stringify(wish));
  }
  /** Whether the user looks at it, for whom the agent's news is seen then. */
  looks() {
    this.#ask({ looks: !document.hidden });
  }

  #take({ anew, earlier, parts, before, detail }) {
    if (detail) return this.#waits.get(detail.id)?.(detail);
    if (before) {
      this.#earlier = 0;
      this.#hold([...before.filter((part) => !this.#at.has(part.id)), ...this.parts]);
      return this.#keepingPlace(() => this.paint());
    }
    if (anew) {
      // Connected again, what came before the first of these is here still.
      const from = this.#at.get(parts[0]?.id);
      if (from === undefined) this.#earlier = earlier;
      this.#hold([...this.parts.slice(0, from ?? 0), ...parts]);
    } else {
      for (const part of parts) {
        const at = this.#at.get(part.id);
        if (at === undefined) {
          this.#at.set(part.id, this.parts.length);
          this.parts.push(part);
        } else this.parts[at] = part;
      }
    }
    // What the agent has taken stands among the rest now.
    const taken = parts.filter((part) => part.you != null);
    this.#said = this.#said.filter(({ at }) => !taken.some((part) => part.at >= at - 5000));
    this.update(this.agent);
  }
  #hold(parts) {
    this.parts = parts;
    this.#at = new Map(parts.map((part, at) => [part.id, at]));
  }

  // ---- What it shows ----

  /**
   * Shows what the user just said until the agent has taken it, and gives what takes it away again. A command for the
   * agent itself never comes back, so it goes after a while.
   */
  say(words) {
    const said = { words: words.trim(), at: Date.now() };
    this.#said.push(said);
    this.paint();
    this.#toEnd("smooth");
    const drop = () => {
      this.#said = this.#said.filter((it) => it !== said);
      this.paint();
    };
    setTimeout(drop, 60000);
    return drop;
  }

  update(agent) {
    this.agent = agent;
    this.#isFollowed ||= agent?.state === "working" && this.#isRead;
    const isAtEnd = this.#left() < NEAR, isFirst = !this.#isRead && this.parts.length;
    this.paint();
    if (isFirst) {
      this.#isRead = true;
      this.#isFollowed = agent?.state === "working";
      this.paint();
      this.#toStart();
    } else if (isAtEnd) this.#toEnd("smooth");
  }

  paint() {
    const isWorking = !this.agent || this.agent.state === "working";
    const blocks = blocksOf(this.parts, this.#isFollowed, isWorking);
    const names = new Set(["earlier", "empty", ...blocks.map(({ name }) => name), ...this.#said.map(({ at }) => at)]);
    this.#kept.keepOnly(names);
    const shown = blocks.map((block) => this.#kept.get(block.name, block, (before) => this.#draw(block, before)));
    if (this.#earlier) shown.unshift(this.#kept.get("earlier", 0, () => make("button", { className: "earlier", textContent: "Earlier", onclick: () => this.#ask("earlier") })));
    shown.push(...this.#said.map(({ words, at }) => this.#kept.get(at, 0, () => make("p", { className: "you waits", textContent: words }))));
    if (isWorking) {
      const running = this.parts.findLast((part) => part.step && !part.step.over || part.ends);
      const step = running?.step, words = !this.agent ? "Starting" : step ? `${step.does} ${step.what}` : "Thinking";
      if (this.does.textContent !== words) this.does.textContent = words;
      const from = step ? running.at / 1000 : this.agent?.since;
      if (this.live.from !== from) {
        this.live.from = from;
        this.live.querySelector("time")?.remove();
        if (from) this.live.append(since(from, lasts));
      }
      shown.push(this.live);
    }
    if (!shown.length) shown.push(this.#kept.get("empty", 0, () => make("p", { className: "note empty", textContent: "Nothing was said here yet" })));
    arrange(this.words, shown);
  }

  #draw({ name, parts, isFold }, before) {
    const [part] = parts;
    if (isFold) return this.#fold(name, parts, before);
    if (part.you != null) {
      const pictures = part.pictures && make("button", { textContent: counted(part.pictures, "picture"), onclick: () => this.#detail(part, counted(part.pictures, "picture"), "") });
      return make("p", { className: "you" }, part.you, pictures);
    }
    if (part.said != null) return make("div", { className: "said", innerHTML: part.said });
    if (part.asked) return make("div", { className: "asked" }, part.asked.map(({ question, answer }) => [make("small", { textContent: question }), make("p", { className: "you", textContent: answer })]));
    if (part.wrong != null) return make("p", { className: `wrong ${part.wrong === "Stopped" ? "calm" : ""}`, textContent: part.wrong });
    return make("button", { className: "note", textContent: part.note, onclick: () => this.#detail(part, part.note, "") });
  }

  /** The steps behind a line, which are only made once it is opened: there may be hundreds. */
  #fold(name, parts, before) {
    const box = before ?? make("div", { className: "steps" });
    const list = make("div"), took = (parts.at(-1).step?.over ?? parts.at(-1).at) - parts[0].at;
    const fill = () => list.childElementCount || list.append(...parts.map((part) => (part.step ? this.#step(part) : this.#draw({ parts: [part] }))));
    const toggle = () => {
      fill();
      void box.offsetHeight;
      this.#open[box.classList.toggle("open") ? "add" : "delete"](name);
    };
    if (this.#open.has(name)) fill();
    box.classList.toggle("open", this.#open.has(name));
    box.replaceChildren(
      make("button", { className: "fold", onclick: toggle }, icon("on", 15), summed(parts), took >= 60000 && make("time", { textContent: lasting(took / 1000) })),
      make("div", { className: "within" }, list));
    return box;
  }

  #step(part) {
    const { step } = part, words = isRun(part) ? make("code", { textContent: step.what }) : [`${step.did} `, make(step.within || step.kind === "change" ? "code" : "span", { textContent: step.what })];
    return make("button", { className: `step ${step.kind} ${step.failed ? "failed" : ""}`, onclick: () => this.#detail(part, isRun(part) ? "Command" : `${step.did} ${step.what}`, step.figure) },
      make("i"), make("span", {}, words), make("em", {}, step.added || step.removed ? changes([step]) : step.figure));
  }

  /** All there is to a part, in a sheet from below. */
  #detail(part, title, figure) {
    const body = make("div", { className: "detail" }, make("p", { className: "waiting", textContent: "…" }));
    below(title, figure, body);
    this.#waits.set(part.id, ({ call, diff, out, pictures, said }) => {
      this.#waits.delete(part.id);
      const text = out && make("pre", { textContent: out.trimEnd() });
      body.replaceChildren(...[
        said != null && make("div", { className: "said", innerHTML: said }),
        call && make("pre", { className: "call", textContent: call }),
        diff != null && make("div", { className: "diff" }, diff.split("\n").map(line)),
        pictures?.map((at) => make("img", { src: `casterm/picture/${this.id}?${new URLSearchParams(at)}`, alt: "" })),
        text && !pictures && text,
      ].flat().filter(Boolean));
      // A command says how it went at its end.
      if (isRun(part) && text) text.scrollTop = text.scrollHeight;
    });
    this.#ask({ part: part.id });
  }

  /** A link leads out of the page, and one that is none leads nowhere. */
  #follow(event) {
    const link = event.target.closest?.("a");
    if (!link) return;
    event.preventDefault();
    if (/^https?:/.test(link.href) && link.getAttribute("href")) open(link.href, "_blank", "noopener");
  }

  // ---- Where it is read ----

  #left() {
    const { scrollHeight, scrollTop, clientHeight } = this.body;
    return scrollHeight - scrollTop - clientHeight;
  }
  #toEnd(behavior = "instant") {
    this.body.scrollTo({ top: this.body.scrollHeight, behavior });
  }
  /** Where the agent's last answer begins, with the line of what it did above it; the end of one that goes on or asks. */
  #toStart() {
    this.#toEnd();
    if (this.agent?.state === "working" || this.agent?.state === "blocked") return;
    const shown = [...this.words.children], folded = shown.findLastIndex((it) => it.matches(".steps, .you, .asked"));
    const from = shown[folded];
    if (from) this.body.scrollTop -= Math.max(0, this.body.getBoundingClientRect().top - from.getBoundingClientRect().bottom + Math.min(from.offsetHeight, 90) + 14);
  }
  /** Changes what is above what is read, and leaves that where it is. */
  #keepingPlace(change) {
    const left = this.#left();
    change();
    this.body.scrollTop = this.body.scrollHeight - this.body.clientHeight - left;
  }
}

/** A line of a change, as `+ 12 text`. */
function line(text) {
  const [, mark, number, rest] = /^([+\- ])(\s*\d*) ?(.*)$/.exec(text) ?? [null, " ", "", text];
  return make("p", { className: { "+": "plus", "-": "minus" }[mark] ?? "" }, number.trim() && make("i", { textContent: number.trim() }), rest || " ");
}
