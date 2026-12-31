# Casterm

A native terminal for working with agents.
Your sessions, tabs and panes live in a daemon, so closing a window ends nothing, and beside the terminals there is what you would otherwise leave them for: an editor, git, pull requests, tests, a debugger, databases, HTTP requests, containers, a browser, a board, notes and a canvas.

It runs any agent CLI, shows which of them work and which wait for you, and works best with [Castro](https://github.com/kinesium/castro).

<picture>
  <source media="(prefers-color-scheme: light)" srcset="assets/frost.webp">
  <img src="assets/ember.webp" alt="An agent at work beside the editor, while another one asks a question at the top of the window, with its answers as buttons">
</picture>

## What it does

- **Terminals** on Ghostty's engine: kitty graphics and keyboard, 24-bit color, links to files and pages, search, and jumps between prompts.
- **Sessions that stay.** Programs keep running without a window, through upgrades, and come back over their screens after a reboot, with agents picking up their conversations.
- **Agents at a glance.** Claude Code, Codex, Castro, omp, pi, OpenCode, Gemini and more: what each does, and one key (⌘J) to the one that waits for you.
- **Questions that come to you.** When an agent asks, its question is at the top of the window with its answers, and ⌘↩ gives the first one from wherever you are.
- **Every session in view.** ⌘E steps back until all of them are side by side, live, with a glow where someone waits.
- **A window of glass**, through which what is behind it shows, blurred and bent, with sparks that rise in it or water that drifts over it. Six themes, sliders for how much shows through, how soft it is and how much it bends, and themes of your own as files.
- **An editor** that saves on its own and works on a file together with your agents, with 25 language servers, which it finds or offers to install, formatters, completions that bring their imports and that you fill in from place to place with a call's parameters above them, go to definition and implementations, usages, any symbol of the project, rename, and a Markdown preview.
- **Git** like a desktop client: stage by file, hunk or line, and the history as a graph.
- **Pull requests** through GitHub's own `gh`: read what they say and change, comment on lines, approve and merge them, and open one from your branch. Their checks show as they run, and what a job wrote that failed goes to an agent with one click.
- **Reviews** of what an agent changed, in one scroll: revert any change, line or file, and put it back. Agents can also ask before an edit, which you change where it stands before you accept it.
- **A browser** agents use as you do, **a board** whose cards you can hand to an agent, **notes**, and **a canvas** you and agents both draw on.
- **Tests** run from their lines, with what became of each beside it and what went wrong where it did, and a pane lists all there are in the project. Vitest, Jest, Playwright, Node, Bun, pytest, .NET, Cargo and Go are known without being set up.
- **Run and debug** what the project says it can run: npm, Cargo, .NET, Go, Python, Make, just and Compose. Breakpoints may hold only where something is so, or write a line instead of stopping.
- **Databases** that the project names in `.env`, Compose, Drizzle, Prisma, Supabase or `appsettings.json`: look through Postgres and SQLite, write SQL with completion, and change rows once you have seen the SQL. Agents may look too, and ask you before they change anything.
- **HTTP requests** in `.http` files, which JetBrains' IDEs, VS Code's REST Client and Visual Studio read too: send the one at the cursor and see its answer beside it, with variables, environments, secrets that stay out of git, and parts of earlier answers. Agents send them as well, without ever seeing a secret, and ask you before they change anything elsewhere than on your computer.
- **Containers** of the project first, and of everything else your `docker` runs: follow their logs, start and stop them, open a shell in one or its port in the browser pane, and see what takes the room on your disk. Whatever would delete data asks you first, by name.
- **Every tool is your agents' too.** They click through your app in the browser pane, stop a failing test in the debugger and look at its values, start servers and answer other terminals, with nothing to set up. You see all of it beside them, and it never takes your keyboard.
- **Your phone** as a remote: read, answer and start agents from anywhere, over [Tailscale](https://tailscale.com), an encrypted network of your own devices. See [Your phone](#your-phone).

## Install

You need Rust and Xcode's command line tools.

```sh
./script/setup             # once: fetches Zig for the terminal engine
./script/bundle --install  # builds Casterm.app, installs it, the casterm command and a skill for agents
```

## Keys

| Keys | |
| --- | --- |
| ⌘K | Find anything: agents, commands, sessions, files |
| ⌘E | See every session from above |
| ⌘\, ⌘⇧E | Show or hide the sessions, the files |
| ⌘O and a letter | Cast a pane: `g` git, `r` review, `p` pull requests, `b` board, `n` notes, `c` canvas, `w` web, `d` debugger, `e` tests, `s` databases, `h` HTTP requests, `o` containers; `f` shows the files |
| ⌘T, ⌘⇧N, ⌘N | New terminal, new agent, new window |
| ⌘⌥O | New session, at home or in a folder |
| ⌘D, ⌘⇧D, ⌘W | Split right, split down, close |
| ⌘⌥ and arrows | Go to the pane beside |
| ⌘J | Go to the agent that waits for you |
| ⌘P, ⌘⇧P, ⌘⇧F | Go to file, go to symbol in the project, find in files |
| ⌘B or ⌘ click, ⌘⌥B, ⌥F7, ⇧F6 | Go to definition, to implementations, usages, rename |
| ⌃Space, ⌘⇧Space | In an editor: show completions, and the parameters of the call |
| ⌃G, ⌃⌘G | In an editor: select the next place with the same text too, or every one |
| ⌥⇧↑ and ⌥⇧↓, ⌘⇧K, ⌘/ | In an editor: move the line, delete it, comment it |
| ⌘↩ | Let the agent that asks go on, in an editor or a diff send the selection to the agent, and in an `.http` file send the request |
| F7, ⌘⌥Z, ⌘Z | In a review: next change, revert the selected lines, put back what you reverted last |
| ⌘R, ⌘⇧R, F7 to F9 | Run, debug, and step |
| ⌃⇧R, ⌃⇧D, ⌘⌥R | Run the test at the cursor, debug it, run the last ones again |
| ⌘F8, ⌘⇧F8 | Set or remove a breakpoint, and say where it stops |
| ⌘Q, ⌘⌥Q | Quit and leave every program running, or end them too |

Find anything lists every command with its keys, and `[keys]` in the settings (⌘,) changes them.
A command of the editor has its keys only there: with `"cmd-d" = "duplicate-line"`, ⌘D duplicates the line as in JetBrains' IDEs, and still splits everywhere else.
In a terminal, every key without ⌘ is the program's, but for Ctrl+Tab.
Panes, tabs, sessions and the sidebars move by dragging, and what is between them makes them larger and smaller.
A tab that is put down beside a pane becomes one, and a pane that is put down among the tabs becomes a tab.
Nothing that runs is closed without a question.

## Your phone

*Remote control from your phone* in ⌘K shows a code for your phone's camera, and helps you to get there:

1. It offers to install Tailscale on the Mac. Sign in there.
2. Get Tailscale on your phone too, and sign in to the same account.
3. Scan the code. Added to the home screen, the page opens like an app.

The page begins with whoever waits for you, and an answer is one tap.
A Castro agent is a conversation there: what you said, a line for all it did, which unfolds down to each change and picture, and its answer.
Any other agent, and every shell, is a terminal as wide as the phone.

<img src="assets/phone.webp" alt="Three pages of remote control on a phone: who waits for an answer, in the dark theme and in the light one, and a terminal">

From then on the phone reaches Casterm wherever it is, for as long as the Mac is awake.
On its charger Casterm keeps it awake, with the lid open.
Remote control stays on until you turn it off, also when the Mac starts again and you open Casterm.

Without Tailscale it works in your own network, and only when you choose that: it is not encrypted there.

Whoever has the code can type into your terminals.
*New code* locks out every device that has the old one, and a phone you lost can be removed in [Tailscale's console](https://console.tailscale.com/admin/machines) from anywhere.
There you can also turn off key expiry for the Mac, or it has to sign in again every half year.

## For agents

Claude Code has Casterm's tools in every pane, without being set up for them.
Agents that read the skills in `~/.agents/skills`, such as Castro, pi, Codex and Copilot, have them once Casterm is installed, which puts one there.

Every tool is a command of `casterm`, a tool of its MCP server and a message on its socket, with the same names:

```sh
casterm browser open localhost:5173      # answers with what is on the page
casterm browser click e5                 # and then with what changed
casterm debug start -- pytest -q         # stops where the test fails, with the variables
casterm run npm:dev                      # a server that goes on beside the others
casterm database query "select 1"        # in the project's own database, which only looks unless you agree
casterm http send login                  # a request the project saved, with its variables and secrets
casterm help browser                     # everything it can do
```

- `casterm mcp` is the MCP server, for agents that take it by hand: `codex mcp add casterm -- casterm mcp`.
- `casterm prompt` gives another agent its next prompt once its turn has ended, where `casterm send` types into whatever is there.
- `casterm skill` prints the skill.
- The socket takes a line of JSON for each request: `{"id":1,"method":"browser","params":{"action":"look"}}`. Its path is in `CASTERM_SOCKET`, and the agent's own pane in `CASTERM_PANE`.

With [kalfa](https://github.com/kinesium/kalfa), agents give each other work, and Casterm has the sessions for it: a worker starts beside your other sessions without moving you, its result comes to the agent that gave the work, and it closes once it is done and you are elsewhere.
There is nothing to set up: every pane says so to kalfa (`KALFA_HOST`), and `casterm kalfa` answers it.
A project's board is then the one list of its work, which you and your agents share.
What you begin with a prompt is there as in progress, with the light of the agent that has it, and moves to For you when that asks you something or has ended its turn.
What you write down waits in To do until you drag it to In progress, hand it to an agent or tell one to take it up, and is then its task.
Click a card and you are with its agent; drag it to Done and it is.
The list is kalfa's, so it is the same in Castro, in Claude Code and in any shell, with or without Casterm.
The cards that a board had before go into it as you first open it, and their file stays beside it as `board.before-kalfa.md`.

## Working on it

See [AGENTS.md](AGENTS.md), [docs/architecture.md](docs/architecture.md) and, for how it looks and moves, [docs/design.md](docs/design.md).

## License

[MIT](LICENSE).
The six themes, and what the glass does to what is behind it, are from [Booster](https://github.com/kinesium/booster), under [MIT](crates/app/src/window/glass/booster.LICENSE).
Commit Mono comes under the [OFL](assets/fonts/OFL.txt), and xterm.js, which reads what programs write for the phone's page, under [MIT](crates/server/web/xterm.LICENSE).
