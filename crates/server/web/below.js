// A sheet that comes from below, for what is looked at or said in between, and goes when it is dragged down or beside it
// is tapped.
import { make } from "./parts.js";

const root = document.getElementById("below");
const sheet = root.firstElementChild;
/** As far as it has to be dragged to go. */
const FAR = 90;

export function below(title, sub, ...parts) {
  const head = make("header", {}, make("i", { className: "grip" }), make("h3", { textContent: title }), sub && make("p", { textContent: sub }));
  sheet.replaceChildren(head, ...parts.filter(Boolean));
  sheet.setAttribute("aria-label", title);
  // It is where it comes from before it comes.
  void root.offsetHeight;
  root.classList.add("open");
}

export function close() {
  if (!root.classList.contains("open")) return false;
  root.classList.remove("open");
  if (root.contains(document.activeElement)) document.activeElement.blur();
  return true;
}

root.onclick = (event) => event.target === root && close();
let from = null;
sheet.addEventListener("pointerdown", (event) => {
  if (!event.target.closest("header") || !event.isPrimary) return;
  from = event.clientY;
  sheet.setPointerCapture(event.pointerId);
  sheet.style.transition = "none";
});
sheet.addEventListener("pointermove", (event) => {
  if (from !== null) sheet.style.transform = `translateY(${Math.max(0, event.clientY - from)}px)`;
});
for (const end of ["pointerup", "pointercancel"]) {
  sheet.addEventListener(end, (event) => {
    if (from === null) return;
    const isFar = event.type === "pointerup" && event.clientY - from > FAR;
    from = null;
    sheet.style.transition = sheet.style.transform = "";
    if (isFar) close();
  });
}
