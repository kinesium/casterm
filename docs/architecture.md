# Architecture

Casterm is one Rust program that plays four parts: the window, the daemon, the command line and an MCP server.

```text
window (GPUI) ─┐                          ┌─ terminals: a PTY and a Ghostty engine each
command line ──┤                          ├─ sessions, tabs, panes, and what agents do
MCP server ────┼── Unix socket ── daemon ─┼─ language servers, the debugger, databases and HTTP requests
Castro ────────┤   one Request enum       ├─ run configurations
phone, browser ┘   (WebSocket for these)  └─ state and screens on disk
```

## Decisions

- **The daemon owns the work, windows only show it.**
  Programs, their screens and the layout live in `casterm serve`, so closing the window, quitting or crashing it loses nothing, and a phone sees what the window sees.
  `casterm upgrade` replaces the daemon by executing the new version in the same process: the programs stay its children, and their terminals' descriptors and the socket stay open, so nobody finds it silent and starts a second one.
  It is also handed what the programs told of themselves (`Told`), such as that an agent reports its own state, since they do not say it again.
  Remote control's socket stays open as well, since whoever uses it may be far from the window that could turn it on again.
  After a reboot, each pane comes back over its saved screen, and agents pick up their conversations.
- **A tab is in one window at a time.**
  A terminal has one size, and a page or a text that is open twice would be two, so each window has tabs of its own and lists no others.
  ⌘N opens one with a new terminal alone, a new tab is in the window it was opened from, and a window closes with its last tab.
  Going to a pane of another window goes to that window.
  Closing a window ends nothing and asks nothing: its tabs go to the window the user was in before, with what only their views had, such as text that could not be saved.
  Quitting closes none: the app writes down each window's tabs and place on the screens in `windows.json`, and opens them all again before it follows the daemon, so that no window takes the tabs of one still to come.
  The daemon knows of one user and of no windows: the window the user was in last follows them, and when an agent opens something in another one, the app tells the daemon where the user still is.
- **A window and a daemon of different builds notice.**
  Both compute the protocol they speak from the types themselves, so nobody minds a version number.
  A window that opens onto a daemon with another protocol makes it its own version.
  One whose daemon is replaced offers to start again, if the protocol is another now or the app's own program is: much of what changes is the window's alone, and leaves the protocol as it was.
- **One engine on both sides.**
  The daemon and the window both run `libghostty-vt` on the same bytes, resizes included, so their screens cannot differ, and attaching sends a snapshot rather than a replay.
  It was chosen over `alacritty_terminal` for a third of the memory per screen, snapshots, kitty graphics and keyboard, and OSC 7501, by which agents say what they are doing.
  It is pinned to a commit of `libghostty-rs`, since snapshots are not in a release yet.
- **A program's images are part of its screen.**
  A program sends an image once and from then on only says where it goes, so whoever gets the screen gets its images too: a window that attaches, and a daemon that takes over.
  That makes a screen as large as 70 MB with six screenshots on it, more than a window may be behind with, so the screen itself never counts as being behind.
  When it did, a window was sent the same screen again and again while its program wrote on.
  Programs send PNGs, which the engine leaves to whoever runs it to read, and it takes a reader for them only before its first terminal.
- **GPUI, through GPUI Kit.**
  It draws natively on the GPU, and its kit has the dock, code editor, diff and Markdown views that Casterm would otherwise write.
  A web view app measured 3.5 times the memory for the same terminals, Swift would tie Casterm to macOS and leave the editor to write, and Tern's libraries are two million lines on a nightly compiler, made for another app.
  The `gpui-fast` backend draws menus above web pages.
- **The window has glass below it, which macOS draws.**
  It is a view of ours at the bottom of the window, under GPUI's own, which is clear wherever nothing is painted.
  The layer with what is behind a window and its filters are the system's own and in none of its headers, as in Booster, from which the numbers are: the material it offers instead puts a gray of its own over what is behind, and its newer glass bends light only at its edge.
  So each part is asked for first, and without it the window has the theme's plain ground.
  What moves on the glass is layers with animations of 10 to 30 pictures a second, which the system draws without the app; its own particles would be drawn at every refresh of the screen.
  A window that lets something through costs GPUI the tiles in which it keeps what is scrolled, as it can only make those over one solid color, so a list is painted anew as it scrolls.
  GPUI paints a shadow below the whole of a thing, which shows where one can see through that, so whatever is outside a pane is painted outside it alone (`light.rs`).
- **What is drawn asks for the colors of what it lies on.**
  Buttons and rows are made by functions that know nothing of their place, and in a light theme that is a light page, a dark well or the black island.
  So the ground is known while something is made and drawn (`theme/ground.rs`), and `cx.tones()` answers for it.
  The kit has one theme for all of a window, and gpui-fast draws every view that asked for a global again once that changes, so it cannot be another one for each ground.
  It has the colors of pages, but for those of code and the one its diffs have for text, which lie in the well.
- **Themes are Booster's, in Booster's form.**
  One set of files for Booster, Casterm and Castro means that a theme looks the same in all three, and that one of the user's own can go from one to the other.
  Fourteen colors to a theme, from which light and shade followed, made a small file and could say nothing of glass.
- **A folder's mark is the daemon's.**
  It gives one as a folder first becomes a session, and keeps all it ever gave in `marks.json` rather than with the sessions, so that a session has its own again when it comes back.
- **One enum is the API.**
  `Request` in `crates/proto` is the socket's messages, the command line's commands and the MCP tools; its doc comments are their help.
  A new capability is a variant and its handler.
  A tool with many actions, as the browser and the debugger are, is one variant with an enum of them, which is a command with subcommands and one MCP tool whose fields lie side by side.
  Agents carry the tools through every session, so their schemas are cut down to what an agent needs, and a test keeps them small.
- **Agents use what the user has, in view of the user.**
  An agent's page, program or run is the one in the pane beside it, not one of its own that nobody sees, so the user can follow it and go on with it.
  An answer says what an action changed, rather than that it was done: the lines of the page that are new, where the program stopped next, what the terminal shows now.
  So an agent need not ask again after each step, and is told what went wrong without having to think of asking.
- **An agent learns of the tools from its terminal.**
  Every pane names a plugin of Casterm's to Claude Code (`CLAUDE_CODE_PLUGIN_DIRS`), which brings the MCP server, whatever account it runs as, and nothing of the user's is written for it.
  No other agent can be told that way, so those read a skill in `~/.agents/skills`, where they share theirs, and which only installing Casterm writes.
  Claude Code gets the server rather than the skill because its MCP servers run outside the sandbox its commands may be in, and because pictures come with the answers.
  A server outlives upgrades of Casterm, so once the daemon speaks another protocol it executes the program that is installed now, with what it was just asked.
- **What an agent opens moves nobody.**
  A command whose answer goes to a program rather than to a terminal leaves the focus where it is, and so does every MCP tool.
  Where a program stops that an agent debugs is shown beside that agent; one the user debugs takes them there, but not out of another session.
- **An agent's next prompt waits for its turn to end.**
  What is typed into an agent that works is a word in between, one that asks takes it for its answer, and where the user has begun to write, it goes out with half a sentence of theirs.
  So `prompt` waits for all of that to be over, and `close-after-turn` for the prompts before it, and for the user to look elsewhere.
  What waits is in the state, so it outlives the window, upgrades and a restart of the computer.
  An agent takes a moment to begin on a prompt and looks idle for that long, so it counts as busy until it does, for five seconds at most, and for a minute as it starts.
- **For kalfa, a pane is a session.**
  [kalfa](https://github.com/kinesium/kalfa) has the work that agents give each other, and no sessions: it asks the program that has them, as [its contract](https://github.com/kinesium/kalfa/blob/main/docs/contract.md) says.
  Every pane names that program and itself (`KALFA_HOST` and `KALFA_SESSION`), and `casterm kalfa` answers with the requests everyone else has, so Casterm knows nothing of tasks.
  Whose session a pane is stands in the variables that kalfa started it with, which come back with it after a reboot.
- **⌘ is Casterm's, and every other key goes to what the user types into.**
  A terminal's program gets Tab, Escape and the function keys too; only Ctrl+Tab is Casterm's.
  The kit has Tab move the focus in the whole window, so terminals and the island take it back, and a click in the window's frame leaves the keyboard where it is.
  A program that asked for no keyboard protocol gets what terminals have always sent, though the engine would send it the codes of newer ones, which a shell types out.
- **What would end with a pane is looked up as it closes.**
  The state says what runs in a terminal only after its program has written something, and a program may start without a word.
  So before a window closes anything it asks the daemon, which looks at the terminal's foreground process and at what the shell has behind its prompt.
  Agents and the command line close what they name without a question, as nobody is there to answer one.
- **The files are in a sidebar and no pane.**
  They show what the user's session has, which is one thing for a window, where each pane had a list of its own that took the room of a tab.
  So `casterm open` on a folder answers with no pane, and tells the window to show it.
  A saved pane of a kind that is gone, or that a newer version has, is left out as the state is read, and the rest of its tab stays.
- **A web page has the keys Casterm leaves.**
  The menu bar comes before the page, so it holds only commands that count everywhere.
  Undoing and selecting everything are offered to the page first, since an editor there has its own way with both.
- **A page takes an agent for the user.**
  Clicks and keys are the system's own events, given to the web view itself rather than sent through the window, so the user's pointer and keyboard stay where they are, and what only a user may start does start.
  Scripts could only make events that pages can tell from real ones.
  What would open a menu or a dialog of the system over the user's window goes by a script instead: lists, files, context menus and what the browser itself drags.
  WebKit draws no frames for a page nobody sees, and gives the keyboard to any page that puts its focus in a field, so Casterm uses some of its methods that are not promised to stay (`page.rs`, `input.rs` and `heard.rs` in `panes/browser`); each is asked for first, and without it only that part is lost.
  A page also hides what is behind it from the pointer, so what the user pulls or drags across the window is heard by the window itself (`render_hearing` in `window/carry.rs`), not by the listeners of elements.
  An embedded Chromium would offer all of this, and debugging of front ends, but it is another browser to ship and to keep safe.
- **A page is read as lines.**
  Each thing on it is a line with its role, name and state under what holds it, as Playwright writes pages for models, and what can be used has a reference that stays with it as long as the page.
  That is a fraction of the page's HTML, and two readings can be compared line by line, which is how an answer has only what changed.
- **Whoever asks a window hears something.**
  Pages are the window's, so the daemon passes on what is asked of them, and answers itself where no window can: when none is open, when it closes meanwhile, when it takes too long, and when it is still of the version before an upgrade and would not understand.
  A page asks the user what they caused, though an agent acts at the same time: within some seconds of a click of theirs, no dialog is answered for them.
- **A project debugs one program.**
  Agents work in many sessions at once, so one for all of Casterm would have each of them end the others'.
  Breakpoints are by file and count for every program.
  Of two starts the last one counts, also while the first is still being built, and what was debugged in a session ends with it.
  Any command starts under the debugger that its first word tells, as tests are what agents debug most.
- **Tests are found in the text, and run by what the project has for them.**
  No runner lists its tests without running their files, and no language server knows them, so they are read from the syntax trees with which the editor colors the same text.
  That takes 50 ms for this repository, and holds while the text is in the middle of a change.
  A command is made for what is wanted as one would type it, and is shown as that, though it is told to write a report as well.
  Runners name their tests in ways of their own, so a report's names are looked for among those that are written: a title may be what became of one with a row of a table in it.
  Some run more than they were told to and count the rest as skipped, so only what was asked for is believed.
  A test that was to run and is in no report has no result any more, rather than the one from before.
- **Tests run once in a project**, in a run among its others, for the reason a project debugs one program: of two starts the last one counts.
  Agents get no tool of their own for tests, as they have the project's command; `casterm test` is there for those who would have to look for it.
- **A breakpoint belongs to a line and not to its number.**
  It moves as lines come and go above it in an editor, and is found again by what its line says in a file that changed while nobody had it open, as agents do.
- **A project's own files say how its databases are reached.**
  They name them already, for the project's own programs, so nothing has to be set up, and what changes there counts at once.
  An address names a service of a Compose file as the containers know it, so it is turned into the port it has on this computer.
  A password stays in those files, or in the keychain for a database the user adds: windows, agents and the state get the address without it.
  The keychain is asked through the system's own tool, since it gives what an app stored only to that very build of it, and the user would be asked for every password again after each upgrade.
- **A database has two sessions, and agents get the one that only looks.**
  In the other one, what the user set or began stays, and changes to rows become a part of a transaction the user has open.
  Whether a statement changes something cannot be told from its text, as a function it calls may, so the database itself has to refuse it: Postgres in a read-only transaction, SQLite with a file opened for reading.
  An agent's statement that is of another kind waits for the user, for as long as an agent waits for it, and then runs in the user's session.
  A tool may not wait as long as a user thinks, so an agent is told to ask the same again, and one that does hears of the first one rather than running it twice.
- **A database answers in text, page by page.**
  Postgres's simple protocol writes every type as people read it, so none has to be known here, and a value is written back as text too, which the database reads as what the column is.
  A page is read with `LIMIT` around the statement, which runs again for the next one.
  A cursor would keep a transaction open for as long as a pane shows rows.
- **Requests are in files that other tools read too.**
  An `.http` file is what JetBrains' IDEs, VS Code's REST Client and Visual Studio have, so a project's requests are in its repository and belong to no program.
  Where those differ, Casterm takes what most of them do: what a file sets itself wins over the environment, since it stands beside the request.
  Of the scripts such a file may have only one use is known, which keeps a part of an answer for other requests, and an answer says when there was more.
- **curl sends them**, the one the system has.
  It trusts whom the keychain does, goes through the user's proxies, and tells each header that goes over the connection and how long each part took.
  What to send comes on its standard input, since every program can read what is on a command line.
  Redirects are followed one by one, so that each is seen, and a password goes to no other server.
- **A secret is told of by its name.**
  A request's variables are replaced twice at once, for the server and for whoever reads what was sent, and only curl gets the first.
  So neither the state, nor what shows, nor an agent has the value of a variable from a file that git ignores or from the user's shell, and only the command that the user copies for a shell does.
- **An agent's request waits for the user where it may change something elsewhere.**
  What goes to this computer is the user's own work in progress, and goes at once.
  Anywhere else only what looks does, and what an agent wrote itself waits too if a secret would go along.
  The user can let agents send anything in an environment, such as that of the tests.
- **What was sent is kept with the project, for the user alone.**
  The daemon has the last answers in files that nobody else on the computer can read, so that yesterday's can be looked at today, and lets go of the oldest.
  Every exchange has a copy of the cookies, and gives back what it changed: a report that takes a minute would otherwise undo the sign-in that happened meanwhile.
- **Answers about code are whole, or say what they wait for.**
  Language servers answer while they load, and then from half a project: that nothing uses a symbol, or that an import is its definition.
  So what agents ask waits until a server has loaded, and an answer that would take too long says what the server is doing instead.
  One server runs for a project, not for each package in it, and ends when nobody has needed it for a while; `rust-analyzer` takes 1.8 GB for this repository alone.
  It goes by the text that editors hold, and otherwise by the disk, which agents change without telling anyone.
  A project that did not load is said with its reason where nothing is found in it, as an agent would take "Nothing found" for the truth.
- **What a server leads to is asked of that server.**
  A definition may be in a package, or in source that a generator makes and that is in no file.
  Another server for such a file would load the package as a project of its own, or know nothing of it, so the one that led there is asked about it from then on.
  Source without a file is written to one that is only read, as editors open and agents read nothing else.
- **Roslyn loads every C# project that builds.**
  It knows only what it is told to load: the solution that holds a file's project, also one beside it or above its submodule, and else the project with all it refers to.
  It gives up a project over an empty entry in its list of frameworks, as in `net10.0-ios;net10.0;`, which builds, and says so only in its log.
  So it runs with a variable by which MSBuild reads a file of Casterm's at the end of such projects, which tidies the list for Roslyn alone; [the fault](https://github.com/dotnet/vscode-csharp/issues/5786) is open since 2023, and a project of the user's is not Casterm's to change.
- **Remote control goes over Tailscale.**
  A phone comes from anywhere then, encrypted, and nobody but the user's own devices finds anything to connect to.
  A way of Casterm's own, such as a relay with [iroh](https://www.iroh.computer), would need a page on a public website, whose owner or thief could take the key of every terminal, and relays that somebody answers for.
  So Casterm helps to set Tailscale up instead: `pairing.rs` offers to install it, and shows the code as soon as it is connected.
- **On its own, remote control opens at Tailscale's address and nowhere else.**
  It moves there from the local network once this computer is connected to Tailscale, and while that is off it waits, rather than go back to where others may listen.
  Only the user takes it to a network, and it is at the same address there after a restart.
  Tailscale is known by its interface, a tunnel with an address out of the range that is Tailscale's alone, since mobile networks and other VPNs share the other one.
  Asking its command line instead would mean finding, starting and reading another program for each of its variants.
  The system tells of changed addresses on a routing socket, and a socket at an address that went away is heard again once that is back, so nothing polls and nothing is opened anew.
  The link has the address and not the computer's name: a phone with iCloud Private Relay often does not find names in `ts.net`.
- **A phone is known by a cookie.**
  The key comes once, in the link's fragment, and the daemon gives a cookie for it that no script can read.
  What a page keeps itself, Safari deletes after a week without a visit, and only cookies go along to an icon on the home screen.
  Browsers show a cookie to every port of a computer, also to a server an agent has just started, so it has a path of Casterm's own, and a page of another origin gets nothing with it.
- **A phone says nothing as it goes.**
  It sleeps, or is out of the network, and the connection looks open for minutes on both sides.
  So the daemon asks every ten seconds whether it is still there, and the page asks the daemon when it has not heard from it, says that the Mac does not answer, and keeps what could not be sent.
  Otherwise an agent's news would count as seen by a phone in a pocket.
- **On a phone an agent is a conversation.**
  A terminal is as wide as the desk it is on, and what an agent says there is wrapped for that and mixed with all it does.
  So the daemon reads the file the agent keeps its conversation in, and gives a phone what was said, and what was done in between in the words Castro has for it.
  It follows the file as it grows: 26 MB are read in 25 ms, of which a phone gets some 100 KB.
  Castro and pi name their file in the command that resumes them, and any other agent shows its terminal.
  What an agent asks still comes off its screen, which alone says what can be answered now, and the conversation adds what each answer means.
- **A phone borrows a terminal's size.**
  A program draws for one width, so a phone has it at its own for as long as it shows it.
  The window's comes back as the phone leaves, or as the user is at the window again.
  Another engine would wrap the lines of the past in its own way, so the phone gets the screen anew after each change.
- **The page draws terminals itself.**
  xterm.js reads what a program writes, but what it draws cannot be scrolled by touch.
  As lines of text a terminal is scrolled, selected and copied as anything else on the phone.
  It has the window's colors whatever look the phone has, since programs asked for those and draw in ones that go with them.
- **Nothing an agent writes can act in the page.**
  A script there could type into every terminal.
  So the daemon makes the HTML of what agents say, in which their own tags are words, and the page may load and run nothing but its own files.
- **An answer's `text` is how people and agents read it**, and its other fields are for programs, so the command line and the MCP server print one and Castro takes the others.
- **macOS knows Casterm by its name, not by its code.**
  Casterm is signed without a certificate, so that anyone can build it.
  To macOS such an app is the very code it has, so each build was another app, and the user was asked again for all they had allowed the one before.
  So `script/bundle` gives it a requirement of its own, by which every build with its name is the same app.
  Another program could take that name, but would gain nothing by it: whatever runs as the user can have the daemon run a command.
  macOS asks in Casterm's name for whatever a program in a pane wants, and the texts in the app's `Info.plist` tell the user so.
  Casterm itself causes no such question, since a folder that holds the user's whole home is no project (`paths::is_project`) and nothing goes through it.
- **The core is one thread.**
  It takes messages in order and sleeps until a message or a deadline, so nothing in it is locked and nothing polls.
- **Boards, notes and canvases are plain files** in formats others know: Obsidian's Kanban, Markdown and Excalidraw.
  Agents edit them with the tools they have, and whatever shows them follows the file.
  They live in the user's `~/.casterm/projects`, or in a project's own `.casterm` folder where it has one, so a repository never gets files nobody asked for.
- **A project has one board, and with kalfa that is kalfa's list of its work.**
  Two views, one for the user's cards and one for the agents' tasks, had them look in both and carry work over by hand.
  The list is kalfa's and not Casterm's, since agents have to have it in any terminal; Casterm keeps nothing of its own beside it, not even what is in which column.
  A note and the task that it became are one card, and what moves that is what happens: it is For you while its agent asks something or has ended its turn, as the daemon knows of every agent.
  So a drag does only what kalfa has a step for, such as making the task of a note, which happens before its agent starts, or ending one.
  The daemon and the window run `kalfa` for it, as they run git, and never read its files, whose form is kalfa's to change.
  What asks through the command line or MCP may be an agent, so it gets none of the user's rights there: kalfa refuses what is only theirs.
- **Cards from before kalfa go into its list as the board is first asked for.**
  The user's file is set aside and not deleted.
  That of a repository with a `.casterm` of its own is its team's and stays, and its cards are known again by their text, so each comes once.
  Without kalfa the file is the board, as is any that is opened by its path.
- **Git is the user's git.**
  Casterm runs it rather than a library, so hooks, signing, credentials and configuration hold.
  An app opened from the Finder has none of the variables that the user's shell sets, so what is run for them gets those from their login shell, which is read once.
- **GitHub is the user's gh**, which is signed in already, so Casterm has no token of its own and keeps nothing of what it reads.
  The window runs it as it runs git, without the daemon, since nobody but the user looks.
  What shows is asked with GraphQL, which gives in one answer of about a second what gh's own commands take several for; what changes something goes through those where there is one.
  What a job wrote comes without a word on its steps, so its lines are told apart by the steps' times and by how the runner begins each.
- **GitHub tells nobody of what changes there.**
  So a pane asks again every ten seconds while checks run, also when it is out of view, until it can say how they went, and otherwise once a minute as long as somebody looks at it.
  A push from the checkout is seen in git's own files, and asked about at once.
- **Docker is the user's docker**, the command that is on this computer, so any engine it talks to is fine: Docker Desktop, OrbStack, Colima, or one on another computer.
  The window runs it as it runs git, without the daemon, and agents have it in their shells.
  What shows is what docker says to programs, which is to inspect every container at once, in a tenth of a second.
  `docker ps` writes for people: a label with a comma in it, as the files of a Compose project have, is two there.
- **The engine says what changes**, on a connection that stays open, so nothing polls.
  Only an engine that was told to start is asked again and again until it is there.
  All panes share what is known of it, and look again only while somebody sees them.
- **A log goes on where it ended.**
  Docker ends a log with its container, also with one that is started again at once.
  So each line comes with its time, and the log is read on from the last one, without what was there already.
- **What goes on ends with the window**, however that ends.
  A log would otherwise be followed for nobody until its container writes again, so docker runs under a shell whose input the window holds, and which ends it once that is closed.
- **What makes containers runs in a terminal**, since it may fetch and build for minutes, and a terminal does not end with the window.
- **What is written about a pull request stays until it is sent.**
  Comments on lines gather in GitHub's own review, which its website goes on with, and what is not even that is kept in a file for each project.
- **An upstream of another name is where a branch came from.**
  A worktree for an agent begins at `origin/main`, which git then takes for its upstream, so such a branch is pushed under its own name.
- **A change is reverted by its own lines.**
  A review reverts a change where its lines still stand together, whatever else changed since, and never touches the user's index.
  Git's own merge calls it a conflict when another change only touches it, as when one turn of an agent adds a function and the next adds one below it.
  What was reverted can be put back until the file changes again, and is kept in the state until the agent asks.
- **An agent that shows an edit waits on its request.**
  So the edit's pane and the agent's question end together, whichever ends first, and nobody has to clean up.
  The text is a file of the agent's, which the window writes with every change, so the agent can take it as it is at any time.
- **Agents hear where the user is, and nothing else.**
  A connection for an agent's pane gets only the place in the editor the user was in last in that session, once they stay there for a moment.
  The whole state goes to windows alone, since every agent would read it for nothing.
- **The user and the agents share the disk.**
  The editor saves a second after the last change, so agents read what the user sees, and takes in what agents change around text that is not saved yet, with the cursor and the view staying on their text.
  It asks only where both changed the same lines, or where the file is gone or cannot be written.
- **A completion that was chosen is told from one that was typed.**
  The kit puts it in and says nothing, but it asks about each text that is typed.
  So a change it did not ask about, after which the text has what an offered completion writes, is that completion.
  Servers have more follow it, as the values of a property or the parameters of a call, which show at once.
- **A completion brings its import, and the user says which where several modules have the name.**
  Most servers name the import only once they are asked about one completion, and doing that for each that shows would ask for hundreds with every key.
  So it is asked for as one is chosen, which rust-analyzer answers only while it has the text from before: the daemon tells no server of a newer one until then.
  The kit does not say which row was chosen, only what was put in, so a name that several modules have is one row, and the menu for fixes asks for the module.
- **More about an answer is asked of the server that gave it.**
  A file may have several, and another one would know nothing of it.
- **A file goes back as it came.**
  In Casterm a text's lines end with `\n`; its encoding, its mark and its line endings are its form, which it is written back in.

## Crates

| Crate | What it is |
| --- | --- |
| `proto` | The state, the requests, the events and the terminal stream, and a client for them |
| `term` | A terminal without a window, on Ghostty's engine |
| `git` | The git client, and pull requests through gh |
| `paper` | Boards, notes and canvases |
| `lang` | Language servers, debug adapters, run configurations and tests |
| `data` | A project's databases: where they are, what is in them, and SQL |
| `http` | A project's HTTP requests: its files, their variables, and curl |
| `containers` | What Docker runs and keeps, through the user's docker |
| `server` | The daemon |
| `app` | The window, the command line and the MCP server |

Each file starts with what it is, so `head -1` of a folder's files is its table of contents.

## Where to change what

| To change | Go to |
| --- | --- |
| What Casterm can be asked: socket, command line and MCP | `proto/src/request.rs`, handled in `server/src/requests.rs` |
| How sessions, tabs and panes move | `proto/src/arrange.rs`; opening and closing them with their programs, `server/src/workspace.rs` |
| What a kind of pane shows | its module in `app/src/panes`, which `panes/mod.rs` lists |
| A command, its chord and its title | a line in `app/src/window/commands.rs`, and what it does in `workspace.rs` or the pane it is for |
| The menu bar | `app/src/window/menus.rs`, which says what may be in it |
| Which tabs each window has and shows, and what closing windows and quitting do | `app/src/window/windows.rs`; how they come back, `kept.rs` beside it |
| What a key sends to a program | `app/src/panes/terminal/keys.rs` for what was pressed, `term/src/input.rs` for its bytes |
| What the island shows, and when | `Reasons::face` in `app/src/window/island/mod.rs`, and its faces beside it; anything can tell the user something with `Note`, or ask them with `ask_which` |
| What Find finds, and what is behind it | `items.rs` and `glimpse.rs` in `app/src/window/island/find` |
| The tools and their letters | `TOOLS` in `app/src/panes/mod.rs` |
| A theme | its file in `app/src/window/theme/presets`, word for word Booster's; the form of one, `file.rs` beside them; the colors that follow from it on each ground, for the kit, for code and for the phone, `tones.rs`; how things should look, and why, [design.md](design.md) |
| What the window's glass does to what is behind it | `app/src/window/glass`: how bright and colorful it may be, `tone.rs`; how the surface on it bends and gathers light, `water.rs`; the embers, `embers.rs`; the layers that macOS draws, `system.rs` |
| What the user sets of the look, and how | `app/src/window/island/looks.rs`, on the settings in `config.rs` |
| A session's mark | `proto/src/mark.rs` for who gets which; how it looks, `app/src/window/marks.rs` |
| The app's icon, also on a phone's home screen | `assets/icon/Casterm.icon`, which Icon Composer opens, and then run `script/icon`; why it looks as it does, [design.md](design.md#the-icon) |
| How strong and how large each light is, and how things lie on what is under them | `app/src/window/light.rs`; an agent's mark and its words, `agents.rs` beside it; light on its way, `flight.rs` |
| How fast things move | `app/src/window/motion.rs` |
| Rows, buttons, bars and keys, as they look everywhere | `app/src/ui.rs` |
| Where panes are in a tab, and how one lies in the glass | `places.rs` and `tiles.rs` in `app/src/window` |
| How tabs and panes are carried, and become each other | `app/src/window/carry.rs` |
| The tabs and the island's room, and the view from above | `top.rs` and `above.rs` in `app/src/window` |
| Where the sidebars are and how large, and what is in them | `sidebar.rs`, and `sessions.rs` and `files.rs` beside it |
| What is asked before something closes | `app/src/window/closing.rs`; what counts as running, `Pty::job` in `server/src/pty.rs` |
| What agents can do with a page | `Browse` in `proto/src/request.rs`, done in `app/src/panes/browser/agent.rs` |
| How agents read a page and find what is on it | `page.js` beside it; what changed in it, `outline.rs` |
| What a page asks, wants or tells | `heard.rs` beside it |
| What agents read of a debugged program | `lang/src/debugger/answers.rs` |
| Which commands start under a debugger, and how | `lang/src/launch.rs` |
| What typing, starting and waiting answer | `server/src/waits.rs` |
| How agents learn of the tools | `server/src/teaching.rs`, `INSTRUCTIONS` in `app/src/mcp.rs` and `app/assets/SKILL.md` |
| A language, its server, formatter or debugger | `lang/src/languages.toml` |
| How files keep their text, and what differs between two texts | `lang/src/text.rs` |
| Saving, and what happens as a file changes on disk | `save` and `follow_disk` in `app/src/panes/editor` |
| What the editor asks of language servers | `intelligence.rs` in `app/src/panes/editor`; what servers are told that it can do, `abilities_of_client` in `lang/src/languages/server.rs` |
| Which completions fit, how they show, and what comes with the chosen one | `completions.rs` in `app/src/panes/editor` |
| When a server has loaded, what it is told of files, and how it says what is wrong | `progress.rs`, `server.rs` and `problems.rs` in `lang/src/languages` |
| What a project can run | `lang/src/runs.rs` |
| What a test looks like in a language | `lang/src/testing/found.rs` |
| Which runner a file's tests are for, and its commands | `lang/src/testing/commands.rs`; how its report is read, `reports.rs`, and how its tests are told apart, `places.rs`, beside it |
| When tests run, and what is kept of them | `server/src/testing.rs` |
| How tests look | `app/src/panes/testing`, whose signs the editor has too; what the editor does with them, `testing.rs` in `app/src/panes/editor` |
| What a click beside a line does, and the editor's menus | `mouse_down` and `menu.rs` in `app/src/panes/editor` |
| Which files name databases, and how | `data/src/found.rs`; what an address may look like, `address.rs` beside it |
| What a kind of database does | `postgres.rs` and `sqlite.rs` in `data/src`; another kind is one more of them |
| What is offered while someone writes SQL | `data/src/complete.rs` |
| What agents ask databases, and what waits for the user | `server/src/databases.rs`; how the user sees it, `asked.rs` in `app/src/panes/database`; how an agent waits for the user's word, there and for requests, `server/src/asks.rs` |
| Rows, how they are changed, and the SQL for it | `app/src/panes/database/grid.rs`, on `data/src/written.rs` |
| What an `.http` file may say | `http/src/parse.rs`; what a variable stands for, `values.rs`, and what is made up for one, `made.rs`, beside it |
| Where environments and secrets are | `http/src/environment.rs` |
| What goes out for a request, and how | `ready.rs` and `curl.rs` in `http/src` |
| When a request is sent, what is kept of it, and which of an agent's wait | `server/src/http` |
| How requests and answers look | `app/src/panes/requests`, whose signs and colors the editor has too; what the editor does with them, `http.rs` in `app/src/panes/editor` |
| Which agents are known, and how | `server/src/agents/rules.toml` |
| How an agent's question and its answers are read, and how one is given | `server/src/agents/questions.rs` |
| What waits for an agent's turn to end, and when it counts as ended | `server/src/agents/turns.rs` |
| What kalfa asks of Casterm | `app/src/kalfa.rs` |
| The work of a project, which Casterm asks kalfa for | `server/src/kalfa/work.rs`, and the cards from before it in `cards.rs` there; how the board shows it, `work.rs` in `app/src/panes/board`, and a board in a file, `cards.rs` there; how cards are carried on both, `held.rs` there; what agents ask of a board, `server/src/boards.rs` |
| What agents show the user, and what they are told of it | `server/src/reviews.rs` and `server/src/locations.rs` |
| What is asked of GitHub, and what is done there | `git/src/github`, whose queries call each field by the name it has in the types beside them |
| How a job's log is told apart by its steps | `git/src/github/log.rs` |
| How pull requests look, and what can be done with one | `app/src/panes/pulls`, whose `standing` in `page.rs` says what is offered when |
| How often GitHub is asked again | `fresh.rs` beside it |
| What is read of a container, and when one has failed | `containers/src/container.rs` |
| What docker's troubles are, and which engines can be started | `containers/src/engine.rs` |
| How logs are followed, and which colors of a program's are understood | `log.rs` and `paint.rs` in `containers/src` |
| How containers and their logs look, and what the disk is taken by | `app/src/panes/containers`; what is asked before any of it is removed, `remove.rs` there |
| How reviews read and revert changes | `git/src/review.rs` and `FileDiff::reverted` in `git/src/diff.rs`; the pane, `app/src/panes/review.rs` |
| Edits agents propose, with the lines they take away | `app/src/panes/proposal.rs` on `inline.rs` |
| What a terminal understands | `term`; what it looks like and how it takes keys and the mouse, `app/src/panes/terminal` |
| What outlives a restart | `server/src/persist.rs` |
| Where remote control listens, and where it goes as the computer changes its network | `server/src/remote.rs`, and `network.rs` beside it for the addresses |
| How a phone is paired, and the ways it can come by | `app/src/window/island/pairing.rs` |
| Who gets into remote control, and what a phone may ask | `server/src/web/mod.rs` |
| What a phone gets of an agent's conversation, and what its steps are called | `server/src/conversation`, sent by `talk.rs` in `server/src/web`; the last words in the list, `glances.rs` beside it |
| The page on phones | `server/web`, where each script starts with what it is; a file that is new there also goes into `server/src/web/assets.rs`. Try it in an iPhone simulator's Safari, whose keyboard, bars and fonts no other browser has |

## How agents are read

An agent that reports itself, with OSC 7501 or `casterm report`, is believed.
For any other, the daemon looks after each burst of output at the terminal's foreground process, its title and its last lines, with the rules in `crates/server/src/agents/rules.toml`, which `config.toml` can extend.

What an agent asks is always read off the screen, as none tells its answers.
The chosen answer has a mark before it, and the others stand in line with it or have the numbers before and after its own.
An answer is given by its number or by going to it, one key at a time, and only while the screen still asks what the user saw.

Whether the user has begun to write to an agent is read there too: its input is the last line with the mark of one, and what an agent suggests in it itself is dim.
