// The field in which the user writes to an agent or a program.
import { icon, keepsKeyboard, make } from "./parts.js";

/** What was written and not sent, by whom it is for. It is there again when the page had to be loaded anew. */
const draft = (name) => `draft ${name}`;
/** The button stops an agent only so long after it sent something, since a second tap may still have meant that. */
const SETTLES = 1200;
const isTouched = matchMedia("(pointer: coarse)").matches;

/**
 * `send` gets the words and says whether they arrived; those that did not are in the field again. While `stops` says so
 * and nothing is written, the button calls `stop` instead. A command is one line, which return enters.
 */
export function field({ name, placeholder, send, stops, stop, isCommand = false }) {
  const text = make("textarea", { rows: 1, placeholder, value: sessionStorage.getItem(draft(name)) ?? "" });
  if (isCommand) {
    Object.assign(text, { autocapitalize: "none", spellcheck: false, enterKeyHint: "go" });
    text.setAttribute("autocorrect", "off");
  }
  const button = make("button", { className: "send", onpointerdown: keepsKeyboard });
  const box = make("div", { className: "say" }, text, button);
  let sentAt = 0;

  const look = () => {
    const isStop = !text.value.trim() && !!stops?.();
    const as = isStop ? "stop" : text.value.trim() ? "" : "off";
    if (button.dataset.as !== as) {
      button.dataset.as = as;
      button.className = `send ${as}`;
      button.setAttribute("aria-label", isStop ? "Stop" : "Send");
      button.replaceChildren(icon(isStop ? "stop" : "up"));
    }
    text.style.height = "auto";
    if (text.scrollHeight) text.style.height = `${text.scrollHeight}px`;
  };
  const write = (words) => {
    text.value = words;
    words ? sessionStorage.setItem(draft(name), words) : sessionStorage.removeItem(draft(name));
    look();
  };
  const go = async () => {
    const words = text.value.trim();
    if (!words) {
      if (stops?.() && Date.now() - sentAt > SETTLES) stop();
      return;
    }
    sentAt = Date.now();
    write("");
    // What the agent does with it is to be read now, for which the keyboard leaves little room.
    if (!isCommand && isTouched) text.blur();
    if (!(await send(words))) write([words, text.value].filter(Boolean).join("\n"));
  };

  text.oninput = () => write(text.value);
  text.onkeydown = (event) => {
    // On a phone return begins a new line in what is written to an agent, as everywhere else there.
    if (event.key !== "Enter" || event.shiftKey || event.isComposing || (isTouched && !isCommand)) return;
    event.preventDefault();
    go();
  };
  button.onclick = go;
  queueMicrotask(look);
  return Object.assign(box, { look, text });
}
