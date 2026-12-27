// Small things that are in more than one place.

/** An element with its properties, its style and its data, and what is in it. What is not there is left out. */
export function make(tag, options = {}, ...children) {
  const { style, data, label, ...rest } = options;
  const made = Object.assign(document.createElement(tag), rest);
  for (const [name, value] of Object.entries(style ?? {})) made.style.setProperty(name, value);
  Object.assign(made.dataset, data);
  if (label) made.setAttribute("aria-label", label);
  made.append(...children.flat(3).filter((it) => it != null && it !== false && it !== ""));
  return made;
}

const DRAWN = {
  back: "M14.5 5 8 11.5l6.5 6.5",
  on: "m9 5.5 6 6-6 6",
  up: "M11.5 18.5V5M5.5 11l6-6 6 6",
  down: "M11.5 4.5V18M5.5 12l6 6 6-6",
  plus: "M11.5 4.5v14M4.5 11.5h14",
  screen: "m5.5 7 5 4.5-5 4.5M12.5 17h6",
  words: "M5 6.5h13M5 11.5h13M5 16.5h8",
  stop: "M7.5 7.5h8v8h-8z",
};
export function icon(name, size = 23) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
  for (const [key, value] of Object.entries({ width: size, height: size, viewBox: "0 0 23 23", class: `icon is-${name}`, "aria-hidden": true })) svg.setAttribute(key, value);
  path.setAttribute("d", DRAWN[name]);
  svg.append(path);
  return svg;
}

export const light = (state) => make("i", { className: `light ${state}` });

/** An agent's name as its makers write it. */
export const nameOf = (agent) => agent.name.split("-").map(upper).join(" ");
export const upper = (words) => words.charAt(0).toUpperCase() + words.slice(1);
/** The last folder of a path. */
export const folderOf = (path) => path.split("/").filter(Boolean).pop() ?? "/";

/** What panes were about before their agents asked something, since a question takes the place of that. */
const abouts = new Map();
const SHELLS = ["terminal", "zsh", "bash", "fish", "sh", "nu"];
/** What a pane is about: its agent's own word, or its title without the names many agents put around it. */
export function titleOf(pane, session) {
  const { agent, content } = pane, folder = folderOf(pane.cwd);
  if (agent?.message && agent.state !== "blocked") abouts.set(pane.id, agent.message);
  const about = agent && abouts.get(pane.id);
  if (about) return about;
  // A shell at its prompt is named by itself or by its folder.
  if (!agent && !content.run && !content.command?.length && [folder, ...SHELLS].includes(pane.title)) return "Terminal";
  const names = [agent?.name, session?.name, folder].map((name) => name?.toLowerCase());
  const said = pane.title.split(" - ").filter((part) => !names.includes(part.trim().toLowerCase())).join(" - ");
  return said || (agent ? nameOf(agent) : pane.title);
}

/** How long ago a moment in seconds is, as short as it can be said. */
export function ago(since) {
  const minutes = Math.floor((Date.now() / 1000 - since) / 60);
  if (minutes < 1) return "now";
  if (minutes < 60) return `${minutes} min`;
  if (minutes < 60 * 24) return `${Math.floor(minutes / 60)} h`;
  return minutes < 60 * 48 ? "yesterday" : `${Math.floor(minutes / 60 / 24)} days`;
}
/** A time that goes on by itself. */
export const since = (moment, words = ago) => Object.assign(make("time", { textContent: words(moment) }), { goesOn: () => words(moment) });
export function lasting(seconds) {
  if (seconds < 60) return `${Math.max(0, Math.round(seconds))} s`;
  const minutes = Math.floor(seconds / 60);
  return minutes < 60 ? `${minutes} min` : `${Math.floor(minutes / 60)} h ${minutes % 60} min`;
}
/** How long something has taken since a moment in seconds. */
export const lasts = (from) => lasting(Date.now() / 1000 - from);
setInterval(() => {
  if (document.hidden) return;
  for (const time of document.querySelectorAll("time")) {
    const words = time.goesOn?.();
    if (words && words !== time.textContent) time.textContent = words;
  }
}, 1000);

/**
 * Has a box hold these elements in this order, and leaves alone what is there already: a tap ends on what it began on,
 * and what is selected stays so.
 */
export function arrange(box, elements) {
  elements.forEach((it, at) => box.children[at] !== it && box.insertBefore(it, box.children[at] ?? null));
  while (box.children.length > elements.length) box.lastElementChild.remove();
}

/** Elements by a name, made anew only as what they are made of changes. */
export class Kept {
  #kept = new Map();
  get(name, from, make) {
    const as = JSON.stringify(from), before = this.#kept.get(name);
    if (before?.as === as) return before.it;
    const it = make(before?.it);
    this.#kept.set(name, { as, it });
    return it;
  }
  /** Forgets those that are no longer named. */
  keepOnly(names) {
    for (const name of this.#kept.keys()) if (!names.has(name)) this.#kept.delete(name);
  }
}

const isCalm = matchMedia("(prefers-reduced-motion: reduce)");
/** Lets what is on both sides of a change go from its old place to the new one. Resolves once it is there. */
export function glide(change) {
  if (!document.startViewTransition || isCalm.matches || document.hidden) return Promise.resolve(change());
  const { ready, finished } = document.startViewTransition(change);
  // The next change may come before this one was seen.
  ready.catch(() => {});
  return finished.catch(() => {});
}

/** Keeps the keyboard where it is as a button is pressed. */
export const keepsKeyboard = (event) => event.preventDefault();

/** The question of a form that is on the agent's screen now, as the agent wrote it. */
export const formOf = (ask, asks) => ask && asks?.find((it) => ask.question.startsWith(it.question.split("\n")[0].slice(0, 40)));

/**
 * The agent's question with its answers. They cannot be given in the moment it comes, or a tap that was meant for
 * something else would approve what nobody has read. A form says what its answers mean, and which one the agent would
 * take; its last answer on the screen is only the way to the user's own words, for which there is a field here.
 */
export function question(ask, form, give, { isWhole = true } = {}) {
  const isYes = /^(yes|allow|approve|accept|proceed|continue|run|ok|send)\b/i, from = performance.now();
  const box = make("div", { className: "answers fresh" });
  const answers = form ? ask.answers.slice(0, form.options.length) : ask.answers;
  const buttons = answers.map((answer, index) => {
    const option = form?.options[index], [words, mark] = option ? [option.label, option.recommended && "recommended"] : answer.split(/ · |\s{2,}/);
    const isTicked = form?.several && /^[■☑✓●]/.test(answer);
    const isFirst = option ? option.recommended && !form.several : index === 0 && isYes.test(answer);
    const button = make("button", { className: isFirst ? "yes" : isTicked ? "ticked" : "" },
      make("b", { textContent: words }, mark && make("em", { textContent: mark })), option?.about && make("small", { textContent: option.about }));
    button.onclick = async (event) => {
      event.stopPropagation();
      if (event.detail > 1 || performance.now() - from < 450 || box.inert) return;
      box.inert = true;
      button.classList.add("given");
      const { error } = await give(index + 1);
      if (!error) return;
      box.inert = false;
      button.classList.remove("given");
    };
    return button;
  });
  if (buttons.length === 2 && !form && answers.every((answer) => answer.length < 14)) box.classList.add("two");
  box.append(...buttons);
  const about = isWhole && !form && ask.detail && !ask.question.includes(ask.detail) && make("p", { className: "about", textContent: ask.detail });
  return [isWhole && make("h4", { textContent: form?.question ?? ask.question }), about, box];
}
