// A terminal as a page of text: its lines are scrolled and selected as any other text on the phone. xterm.js reads what
// the program writes, and has nothing to do with how it looks, as its own drawing cannot be scrolled by touch.
import { ask, hears, isLost, socketTo } from "./link.js";
import { make } from "./parts.js";

const SIZE = 12.5;
const FONT = `${SIZE}px "Commit Mono", ui-monospace, Menlo, monospace`;
/**
 * So many lines are kept. Once there are more, the screen is asked for anew, with the last of its past; but while the user
 * reads further up, only at twice as many, from where on xterm.js would drop the first ones.
 */
const KEEPS = 4000;
const NEAR = 60;
/** What a finger has to move for a program that has the whole screen to scroll by a line. */
const STEP = 16;

const hex = (rgb) => `#${rgb.map((one) => one.toString(16).padStart(2, "0")).join("")}`;
/** The 240 colors after the 16 a theme has, which are the same everywhere. */
const FIXED = [
  ...Array.from({ length: 216 }, (_, at) => hex([at / 36, (at / 6) % 6, at % 6].map((one) => [0, 95, 135, 175, 215, 255][Math.floor(one)]))),
  ...Array.from({ length: 24 }, (_, at) => hex([8 + at * 10, 8 + at * 10, 8 + at * 10])),
];
const escaped = (text) => text.replace(/[&<>"]/g, (one) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[one]);

const frame = (tag, body) => {
  const bytes = new Uint8Array(5 + body.length);
  bytes[0] = tag;
  new DataView(bytes.buffer).setUint32(1, body.length, true);
  bytes.set(body, 5);
  return bytes;
};

export class Screen {
  #socket = null;
  #isOver = false;
  /** The text of each line as it is shown, and how many of the first will never change again. */
  #lines = [];
  #settled = 0;
  #isWhole = false;
  #hasCursor = true;
  #palette = FIXED;
  #widths = new Map();
  #drawing = 0;

  constructor(id) {
    this.id = id;
    this.paper = make("div", { className: "paper" });
    this.body = make("div", { className: "scroll screen" }, this.paper);
    this.element = make("div", { className: "holds" }, this.body);
    this.#scrollsPrograms();
    this.#start();
  }

  async #start() {
    const [{ Terminal }] = await Promise.all([import("./xterm.mjs"), document.fonts.load(FONT).catch(() => {})]);
    if (this.#isOver) return;
    const pen = document.createElement("canvas").getContext("2d");
    pen.font = FONT;
    this.pen = pen;
    this.letter = pen.measureText("M").width;
    this.terminal = new Terminal({ ...this.#room(), scrollback: KEEPS * 2, allowProposedApi: true });
    this.terminal.onWriteParsed(() => this.#drawSoon());
    const cursor = (isOn) => (numbers) => {
      if (numbers.includes(25)) this.#hasCursor = isOn;
      return false;
    };
    this.terminal.parser.registerCsiHandler({ prefix: "?", final: "h" }, cursor(true));
    this.terminal.parser.registerCsiHandler({ prefix: "?", final: "l" }, cursor(false));
    this.connect();
    let wide = this.body.clientWidth;
    // The keyboard takes room from below, which the program need not know. A phone on its side is another width.
    this.eye = new ResizeObserver(() => {
      if (this.body.clientWidth === wide || !this.body.clientWidth) return;
      wide = this.body.clientWidth;
      this.#fit();
    });
    this.eye.observe(this.body);
  }

  /** Has the program draw for this phone, if it does for another width: that of the phone on its side, or the Mac's. */
  #fit() {
    const { cols, rows } = this.#room();
    if (!this.terminal || cols === this.terminal.cols) return;
    const size = new DataView(new ArrayBuffer(8));
    size.setUint16(0, cols, true);
    size.setUint16(2, rows, true);
    this.#tell(2, new Uint8Array(size.buffer));
  }

  /** The columns and rows there is room for. */
  #room() {
    const style = getComputedStyle(this.body), sides = parseFloat(style.paddingLeft) + parseFloat(style.paddingRight);
    const ends = parseFloat(style.paddingTop) + parseFloat(style.paddingBottom);
    const cols = Math.floor((this.body.clientWidth - sides) / this.letter), rows = Math.floor((this.body.clientHeight - ends) / parseFloat(style.lineHeight));
    return { cols: Math.max(20, cols), rows: Math.max(10, rows) };
  }

  connect() {
    if (this.#isOver || !this.terminal) return;
    const { cols, rows } = this.#room();
    const before = this.#socket, socket = socketTo(`pane/${this.id}?cols=${cols}&rows=${rows}`);
    this.#socket = socket;
    before?.close();
    socket.binaryType = "arraybuffer";
    socket.onopen = () => this.looks();
    socket.onmessage = ({ data }) => {
      hears();
      if (typeof data === "string") return this.#wears(JSON.parse(data).colors);
      const tag = new Uint8Array(data)[0], body = new Uint8Array(data, 5);
      if (tag === 0) this.terminal.reset();
      if (tag <= 1) this.terminal.write(body);
      if (tag === 0) this.#lines.length = this.#settled = 0;
      if (tag === 2) {
        const size = new DataView(data, 5);
        this.terminal.resize(size.getUint16(0, true), size.getUint16(2, true));
      }
    };
    // The state says when the terminal itself is gone. The link says when there is a connection again.
    socket.onclose = () => setTimeout(() => this.#socket === socket && !isLost() && this.connect(), 1500);
  }

  close() {
    this.#isOver = true;
    this.#socket?.close();
    this.eye?.disconnect();
    this.terminal?.dispose();
  }

  #tell(tag, body) {
    if (this.#socket?.readyState === WebSocket.OPEN) this.#socket.send(frame(tag, body));
  }
  looks() {
    this.#tell(5, new Uint8Array([document.hidden ? 0 : 1]));
    if (!document.hidden) this.#fit();
  }
  /** Types something as it is, for a program that takes each key by itself. */
  type(text) {
    this.#tell(4, new TextEncoder().encode(text));
  }
  /** Whether the program has the whole screen, and so takes each key by itself. */
  get isWhole() {
    return this.#isWhole;
  }

  /** The Mac's colors: programs asked for them and draw in ones that go with them, whatever look the phone has. */
  #wears({ foreground, background, cursor, ansi }) {
    this.#palette = [...ansi.map(hex), ...FIXED];
    for (const [name, rgb] of Object.entries({ foreground, background, cursor })) this.body.style.setProperty(`--${name}`, hex(rgb));
  }

  // ---- How it is drawn ----

  #drawSoon() {
    this.#drawing ||= requestAnimationFrame(() => {
      this.#drawing = 0;
      if (!this.#isOver) this.#draw();
    });
  }

  #draw() {
    const now = this.terminal.buffer.active, isWhole = now.type === "alternate";
    const { scrollHeight, scrollTop, clientHeight } = this.body, isAtEnd = scrollHeight - scrollTop - clientHeight < NEAR;
    // The program cleared its past, or another screen is there.
    if (now.baseY < this.#settled || isWhole !== this.#isWhole) this.#settled = 0;
    if (isWhole !== this.#isWhole) {
      this.#isWhole = isWhole;
      this.body.classList.toggle("whole", isWhole);
      this.onwhole?.();
    }
    const cursor = now.baseY + now.cursorY;
    let end = now.length;
    // Below the prompt there is nothing yet.
    if (!isWhole) while (end > cursor + 1 && !now.getLine(end - 1)?.translateToString(true)) end--;
    for (let y = this.#settled; y < end; y++) this.#put(y, this.#line(now.getLine(y), y === cursor && this.#hasCursor ? now.cursorX : -1));
    while (this.paper.childElementCount > end) this.paper.lastElementChild.remove();
    this.#lines.length = end;
    this.#settled = Math.min(now.baseY, end);
    if (isAtEnd) this.body.scrollTop = this.body.scrollHeight;
    if (now.baseY >= (isAtEnd ? KEEPS : KEEPS * 2)) this.connect();
  }

  #put(y, html) {
    if (this.#lines[y] === html && this.paper.children[y]) return;
    this.#lines[y] = html;
    const line = this.paper.children[y] ?? this.paper.appendChild(make("p"));
    line.innerHTML = html;
  }

  /** A line as HTML: runs of letters that look alike. */
  #line(line, cursorX) {
    let html = "", run = "", look = "";
    const flush = () => {
      if (run) html += look ? `<span style="${look}">${run}</span>` : run;
      run = "";
    };
    const last = Math.max(line.length ? this.#lastOf(line) : 0, cursorX + 1);
    for (let x = 0; x < last; x++) {
      const cell = line.getCell(x, this.cell);
      if (!cell) break;
      this.cell = cell;
      const wide = cell.getWidth();
      if (!wide) continue;
      const own = x === cursorX ? "color:var(--background);background:var(--cursor)" : this.#look(cell);
      if (own !== look) {
        flush();
        look = own;
      }
      const text = cell.getChars() || " ";
      // A sign that comes from another font would push what is after it aside.
      run += this.#fits(text, wide) ? escaped(text) : `<i style="width:${wide * this.letter}px">${escaped(text)}</i>`;
    }
    flush();
    return html || " ";
  }
  /** Where the last thing to see on a line ends. */
  #lastOf(line) {
    for (let x = line.length - 1; x >= 0; x--) {
      const cell = line.getCell(x, this.cell);
      if (cell && (cell.getChars().trim() || !cell.isBgDefault() || cell.isInverse())) return x + 1;
    }
    return 0;
  }

  #look(cell) {
    const color = (isDefault, isRgb, number) => (isDefault ? "" : isRgb ? `#${number.toString(16).padStart(6, "0")}` : this.#palette[number]);
    let ink = color(cell.isFgDefault(), cell.isFgRGB(), cell.getFgColor()), ground = color(cell.isBgDefault(), cell.isBgRGB(), cell.getBgColor());
    if (cell.isInverse()) [ink, ground] = [ground || "var(--background)", ink || "var(--foreground)"];
    const lines = [cell.isUnderline() && "underline", cell.isStrikethrough() && "line-through"].filter(Boolean).join(" ");
    return [
      ink && `color:${ink}`, ground && `background:${ground}`, cell.isBold() && "font-weight:700", cell.isItalic() && "font-style:italic",
      cell.isDim() && "opacity:.6", cell.isInvisible() && "visibility:hidden", lines && `text-decoration:${lines}`,
    ].filter(Boolean).join(";");
  }

  #fits(text, wide) {
    if (text.length === 1 && text.charCodeAt(0) < 0x250) return true;
    let width = this.#widths.get(text);
    if (width === undefined) this.#widths.set(text, width = this.pen.measureText(text).width);
    return Math.abs(width - wide * this.letter) < 0.3;
  }

  /** A finger scrolls a program that has the whole screen as a wheel would, since it keeps its past to itself. */
  #scrollsPrograms() {
    let from = null;
    this.body.addEventListener("touchstart", ({ touches }) => { from = touches.length === 1 ? touches[0].clientY : null; }, { passive: true });
    this.body.addEventListener("touchmove", (event) => {
      if (from === null || !this.#isWhole) return;
      const lines = Math.trunc((event.touches[0].clientY - from) / STEP);
      event.preventDefault();
      if (!lines) return;
      from += lines * STEP;
      const isUp = lines > 0, count = Math.min(Math.abs(lines), 8);
      if (this.terminal.modes.mouseTrackingMode === "none") ask("press", { pane: this.id, keys: Array(count).fill(isUp ? "Up" : "Down") });
      else this.type(`\x1b[<${isUp ? 64 : 65};${Math.ceil(this.terminal.cols / 2)};${Math.ceil(this.terminal.rows / 2)}M`.repeat(count));
    }, { passive: false });
  }
}
