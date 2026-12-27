// Remote control's page: where the user is in it, and what comes to them from elsewhere.
import { close } from "./below.js";
import { Home, agents, sessionOf } from "./home.js";
import { begin, known, on } from "./link.js";
import { glide, light, make } from "./parts.js";
import { Page } from "./pane.js";

const view = document.getElementById("view"), away = document.getElementById("away"), island = document.getElementById("island");
const home = new Home((id, said) => go(id, said));
/** The pane that is open, or none in the list. */
let page = null;

// ---- Where the user is, which the phone's own way back knows too ----

function show(id, said) {
  close();
  page?.close();
  page = id ? new Page(id, { leave: () => leave(), said }) : null;
  view.replaceChildren((page ?? home).element);
  if (!page) home.paint();
  dress();
}
function go(id, said) {
  history[page ? "replaceState" : "pushState"]({ pane: id }, "");
  home.opened = id;
  if (!page) home.paint();
  return glide(() => show(id, said));
}
/** Whether the page goes back by its own button. The phone's gesture has shown the list already as it is over. */
let isOwn = false;
function leave() {
  isOwn = true;
  // A page that was loaded anew in a pane has no list before it.
  history.state?.pane && history.length > 1 ? history.back() : back();
}
function back() {
  const id = history.state?.pane;
  const change = () => show(known.state?.panes.some((pane) => pane.id === id) ? id : null);
  home.opened = page?.id ?? null;
  const done = isOwn ? glide(change) : Promise.resolve(change());
  isOwn = false;
  done.then(() => {
    if (page) return;
    home.opened = null;
    home.paint();
  });
}
addEventListener("popstate", back);

// ---- What Casterm tells ----

on.away = (why, isOut) => {
  away.textContent = why;
  document.body.classList.add("away");
  if (!isOut) return;
  page?.close();
  page = null;
  document.body.classList.remove("there");
  view.replaceChildren();
};
on.back = () => {
  document.body.classList.remove("away");
  away.textContent = "";
  if (document.body.classList.contains("there")) return page?.back();
  document.body.classList.add("there");
  // Loaded anew, it is where it was.
  const id = history.state?.pane;
  show(known.state.panes.some((pane) => pane.id === id) ? id : null);
};
on.glance = () => (page ? page.update() : home.update());
on.state = (before) => {
  if (page?.isGone) {
    history.replaceState(null, "");
    glide(() => show(null));
  }
  page ? page.update() : home.update();
  dress();
  if (page && before) tell(before);
};

/** The light from above has the color of who waits. */
function dress() {
  const [first] = agents().waiting;
  document.documentElement.dataset.lamp = first?.agent.state ?? "";
  // Safari before 26, and Chrome, color their bar by this rather than by what is at the page's edge.
  document.querySelector("meta[name=theme-color]").content = getComputedStyle(document.querySelector(".edge")).backgroundColor;
}
matchMedia("(prefers-color-scheme: light)").addEventListener("change", () => known.state && dress());

/** Tells of an agent elsewhere that has come to want the user. In the list nothing need be told. */
function tell(before) {
  const was = new Map(before.panes.map((pane) => [pane.id, pane.agent?.state]));
  const news = agents().waiting.find(({ pane, agent }) => pane.id !== page.id && was.get(pane.id) !== agent.state);
  if (!news) return;
  const { pane, agent } = news;
  // Its last words come a moment after its word that it is done.
  setTimeout(() => {
    const says = { blocked: agent.ask?.question ?? agent.message ?? "Asks something", failed: "Failed", done: known.glances.get(pane.id)?.said ?? "Is done" }[agent.state];
    const note = make("button", { className: agent.state, onclick: () => go(pane.id) }, light(agent.state), make("b", { textContent: sessionOf(pane.id)?.name }), make("span", { textContent: says }));
    note.onanimationend = () => note.remove();
    if (page && page.id !== pane.id) island.replaceChildren(note);
  }, 300);
}
island.addEventListener("click", () => island.replaceChildren());

document.addEventListener("visibilitychange", () => page?.looks());

// ---- The keyboard, which Safari lays over the page rather than make that smaller ----

const seen = window.visualViewport;
function fit() {
  // Zoomed in, less of the page is seen for another reason.
  if (seen.scale > 1.01) return;
  // The window's own height is wrong for a moment as the keyboard comes, and nothing tells when it is right again.
  const hidden = Math.max(0, document.documentElement.clientHeight - seen.height - seen.offsetTop);
  document.body.style.setProperty("--keyboard", `${hidden}px`);
  document.body.classList.toggle("typing", hidden > 120);
  // Safari moves the page to have the field in view, which it is anyway.
  if (scrollY) scrollTo(0, 0);
}
seen?.addEventListener("resize", fit);
seen?.addEventListener("scroll", fit);

begin();
