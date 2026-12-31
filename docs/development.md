# What working on Casterm teaches

What building and trying Casterm teach that the code does not say.
[architecture.md](architecture.md) has why the parts are as they are, and [AGENTS.md](../AGENTS.md) how we work.

## Trying a change in the running app

- Everything is tried on a throwaway home, by `CASTERM_HOME`, and never on the user's own.
  In a pane of Casterm, `CASTERM_PANE` and `CASTERM_SOCKET` name the user's: run a development build's command line as `env -u CASTERM_PANE -u CASTERM_SOCKET CASTERM_HOME=… ./target/debug/casterm`.
- `script/drive` goes straight to GPUI, past all that macOS does with an event before.
  What is about keys, menus, the focus or web pages is tried with `script/native`, which sends the system's own events.
- `script/drive start` leaves a daemon running that is older than the build.
  After a change in `server` or a library it uses, run that build's `casterm upgrade`, or end it with `script/drive stop` first.
- A window that crashed says why in `$CASTERM_HOME/window.log`.

What to know of `script/drive`:

- Places are `x y` in points, while a screenshot has twice as many pixels.
  `click 400 210 count=2`, `click 400 210 mods=cmd`, `click 400 210 right`, `scroll 700 600 0 -6000`, `resize 900 700`, `click label:"Run it"` and `find role:menuitem` all work, and `type` leaves out spaces at both ends.
- `click label:…` finds pills, but not the window's tabs, nor most buttons that are only an icon: those by their place.
- A hidden window draws only while it is driven, so what follows a draw comes late: `wait` before a screenshot.
  A note in the island lasts 4 to 8 seconds.
- An unseen window is never active, so a click in a pane does not make it the user's.
  Click its header first, or say `casterm focus PANE`.
- A web page is the system's, and is not in the screenshots; `casterm browser eval` asks it.
- A right click in an editor opens a menu of the system's, which holds up the driver until the window is started again.
- `appearance light` does not switch Casterm's own theme: write `appearance = "light"` below `[window]` in the home's `config.toml`.
- On a real board, end a drag with `key escape` before `up`, or the user's tasks change.

What to know of `script/native`:

- The window draws only while it is driven here too, and what listens to a drag is there only once that has been drawn.
  So let it draw before a drag and after each step of one, with `script/drive "wait 250"`.
- A dead key, as for an accent, composes nothing, since the system does that only for the app that is really in front.
- While the Mac's display is off, the system has none, so a window opens in the middle of nothing, and places in it may be a little off.
  `pmset -g log | grep "Display is turned"` tells since when.

Stand-ins, so that nothing of the user's is touched:

- **GitHub:** a `gh` of your own first in the `PATH` that `script/drive start` is run with, which answers from a file and writes down what it was asked.
  A window that is started with an app's bare environment takes the login shell's `PATH`, and so the real one.
- **Docker:** an engine of your own, `docker run -d --privileged --name casterm-try-engine -e DOCKER_TLS_CERTDIR="" -p 127.0.0.1:23750:2375 docker:dind`, with `DOCKER_HOST=tcp://127.0.0.1:23750` for every command and for `script/drive start`.
  An empty `DOCKER_HOST` is the user's engine.
- **Agents:** Castro with a model that answers from a script, as Castro's `npm run look` runs it, shows what only a real agent does.
  A stand-in started with `exec -a claude python3` loses its name on macOS, so wrap it in a shell script of that name.

## Tests

- Some need what is not always there, and say nothing without it: `CASTERM_TEST_ROSLYN=1` with a `CASTERM_HOME` for `casterm-lang`, `CASTERM_TEST_DOCKER=1` for `casterm-containers`, and `CASTERM_TEST_POSTGRES` with an address for `casterm-data`.
- "recursion limit reached while expanding `#[test]`" comes from `use super::*` in a file that has `use gpui_kit::*`, which brings a `test` of its own.
  Import the names one by one in the test module.
- A new request needs an answer in `Desk::act` in `app/src/window/windows.rs` once a test there reaches it.
- File events do not arrive in the tests of `windows.rs`; ⌘S reads the disk first and serves in their place.
- A test that fails now and then shows it when several copies of the test binary run at once: one after the other, 200 runs passed.
- A CI run that ends with "The job was not acquired by Runner of type hosted" says nothing of the code, only that GitHub had no free Mac: run it again.

## GPUI and its kit

- "cannot update … while it is already being updated" ends the window.
  A view that is updated from within another one needs `cx.defer`, or the other one observes it.
- `.context_menu()` and `.test_support()` give another type back, so they go last, after `on_click` and `on_drag`.
  `cargo check` does not see the second, which needs the feature `driver`.
- A container that scrolls only sideways takes the wheel's up and down for that too, unless it has `restrict_scroll_to_axis()`.
- Over a web page nothing that needs the pointer over it hears anything, since the page's hitbox blocks the mouse: `render_hearing` in `carry.rs` listens on the window instead.
- `apply_lsp_edits` does nothing on a read-only editor, without an error.
  The kit's `Editor` sets read-only anew each time it is drawn, so it has to be told there.
- A view that takes a ⌘ click itself has to call `clear_hover_state`, or the hover card stays.
- A text that is only read goes through `ui::reading`, which has the key context `Reading`; without that, ⌘↩ sends none of it to an agent.
- The sources are in `~/.cargo/registry/src`: `gpui-fast`, `gpui-component` and `gpui-webview`.

## The daemon

- What it tells about a pane it has just opened needs `self.tell_state()` first, or the window hears of it before it knows the pane.
- A struct that is kept on disk needs `#[serde(default)]` on each new field, or a file from before cannot be read.
- A folder is made real before it is compared, as `/tmp/x` is `/private/tmp/x` on a Mac.
- The tools for agents take less than 15,000 bytes, which a test holds, so a new one may need shorter words elsewhere.

## Language servers and programs

- Roslyn's addresses for generated source change with every run, so a file from an earlier server means nothing to the next.
- `docker logs -f` ends with its container, also with one that starts again, so a log goes on from the time of its last line.
- A long command for the window runs below a small shell that ends it as its input closes, or a window that is killed leaves it behind.

## Installing

`script/bundle --install` makes the new version the running daemon in the same process, so terminals live on, also the one it is called from.
The window stays the old version until it is started again, which its note offers.
Compare `pgrep -P PID` of the daemon before and after: one child may change, `caffeinate`, and no terminal.
