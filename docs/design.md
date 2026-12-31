# How Casterm looks and moves

The window is one piece of glass.
What lies behind it shows through, blurred and bent and in the tone of the theme.
Terminals, code and pages lie in it as smoked sheets, and a black island at the top finds, asks, answers and tells.

This is the design language of [Booster](https://github.com/kinesium/booster), which Casterm and Castro share: the same six themes, the same file for one of your own, and the same words for what color and light mean.
The layout is Casterm's own.

This page says how things look and why.
How strong, how large and how fast is in the code, each in one place, which [architecture.md](architecture.md#where-to-change-what) finds.

## What decides

- **Light is attention.**
  A thin rim of it is around the pane you are in, and around what you opened in the island.
  An agent that asks burns amber, which you see from the corner of your eye, and nothing else is amber.
- **One place for whatever is not a pane.**
  The island finds, asks, answers and tells.
  There is no status bar and no pile of notices, and no sidebars until you call them.
- **It comes to you, and then makes room.**
  A question opens for four seconds and draws back to one line.
  It never takes the keyboard, and it never lies over a tab.
- **Nothing is said twice.**
  While the sessions are in their sidebar, agents ask there, and the island only burns.
  An editor's bar says where its file is, as the header over it has the name, and that it is only read where nobody may write it, as nothing happens then when one types.
- **Nothing is squeezed.**
  Tabs, and panes seen from above, keep a size at which one can tell them apart, and what does not fit is scrolled to.
- **Step back to see, step in to work.**
  ⌘E shows every session side by side, with a rim of amber where someone waits.
- **Keys never wait for motion.**
  What a key starts is done at once, and what is seen of it comes after.
- **Nothing is approved unread.**
  An answer counts only for a question that was there to be read.
- **Nothing ends by accident.**
  Whatever closes is asked about first, but for a terminal in which nothing runs.

## The glass

The ground of the window is what lies behind it.
macOS draws it, so it keeps step with the window as that moves, other windows show through too, and an app at rest does nothing for it.

- **It is blurred and bent.**
  The picture of a surface says for each point how far what is behind it moves.
  A soft picture has little left to bend, so what makes it water to the eye is the light: rays that fall evenly on the waves gather in lines, and where they do, what is behind is brighter.
- **Water drifts over it**, two layers over each other, by a tile in a minute, so it never looks the same twice.
  In Ember the air over the glow shimmers instead: its waves stand upright and rise, embers breathe at the foot of the window, and sparks climb from them, sway and go out.
- **The tone of the theme lies over all of it**, as one color to see through.
  Whatever moves below, what a word lies on stays within a band in which it can be read, over a white window and over a black one, and a test holds every theme to that.
- **A soft light comes from two corners**, and a fine grain hides the steps of a soft picture.

What has no glass is what must not let anything through: the island, menus and what is dragged, which are pieces of the same glass with light of their own, and what stays in place while a list scrolls below it.
Before macOS 26 there is no such glass, and the ground is the theme's plain one with its lights.

*Appearance* in ⌘K has the themes and three sliders, over the window they change, which is not dimmed for once: how much shows through, how soft that is, and how much it bends.
Above the middle quiet words get harder to read over something bright, which the slider says.
The sliders go in steps that look alike, not in ones that count alike, since the eye sees a blur by its share.

## The sheets

- **A pane lies in the glass** as smoked glass, darker and calmer than what is around it, with a hairline around it and light on its lower lip.
- **The rim of light is where you are.**
  It is brightest above, in the accent of the theme, and goes along to the next pane below the others, through whose glass it shows as it passes.
  A pane that is alone has none, as there is nothing to tell it from.
- **What you are not in steps back** a little, and shows less of itself.
- **What lies on a page as a thing of its own is a plate of light**, as a card of the board.
  One that asks is amber as a whole.
- **The light on what an agent uses of a page** is blue, as of any agent that works, in a ring that fades within a second.
  You see where it clicks as you would see someone's hand.

## Color

Six themes ship.
**Ember**, warm and the usual one, **Deep water**, blue with a green light, **Plum**, violet, and **Smoke**, without a color of its own.
**Agent light** takes the color of the session you are in, so you know the place before you read a word.
**Frost** is light glass for a bright room: its pages are light too, while terminals, code and the island stay dark in every theme.

A theme has the colors of two grounds, since a word needs another ink on light glass than in a dark well.
So whatever is drawn asks for the colors of what it lies on: the glass, the well, a page or the island.
One of your own is a file in `~/.casterm/themes`, in Booster's form: it names only what it changes of the theme it is `from`, and an edit shows at once.

A program in a terminal has the theme's colors for its own, and Castro draws in the theme they are of.
One that asked to hear of it (mode 2031, as Castro does) is told as they change, so what already runs goes along with the window.

In every theme amber is waiting, the cool blue is working, green is done and red failed.
The accent is where you are, and the main thing to do.
Violet is what is not saved.

## Marks

A name must be read, and a color is seen.
So each session has a mark: two letters on a color, which no other folder has, and which it keeps for good, also while it is closed.
The mark stands wherever a session is named, and looks the same in every theme.
Its colors keep away from those of the states, and it is square where those are round.

## The icon

Casterm begins with a caster, so its icon is a mage, lit as the window is.
The brim of his hat is the edge of the light: above it is the sky at dusk, and below it his face in the shade, in which his eyes are two cursors.
They burn amber, as whoever waits for you does.

- **It is told apart by its color and its face.**
  macOS gives every icon the same outline, and most terminals have a prompt on a near-black plate.
- **It is judged small.**
  At 16 pixels it is still a hat over two lit eyes, and nothing in it is finer than that allows.
- **macOS draws the glass.**
  Shadows and the light on edges are the system's, which has its own for each look and version.
  Only the glow of the eyes is drawn, since it lies on no edge.
- **It works without color.**
  In the clear and tinted looks of macOS black is see-through, so there the sky is what is drawn, and his face is the glass.

## Type and space

- The interface has the system's own font, and only a question is larger, so that words stay quiet and the light does the talking.
- Terminals and code have Commit Mono.
  It lacks a few signs agents write, such as `❯` and `✻`, which come from the font behind it.
- The larger a thing, the rounder its corners: rows, cards, panes, the island.
- A button is a round plate in the light of what it does: quiet, the main way on, or the answer that lets an agent go on.
- What is written into lies in a hollow, and what can be picked up lies on the pane.

## States

Each agent has a mark for its state, and its shape says what its color says.

| State | Mark |
| --- | --- |
| Asks | Amber, with a halo |
| Works | Blue, breathing |
| Done, not seen yet | A green tick |
| Failed | A red cross |
| Idle | A ring, not lit |

## The top

From the left: the window's buttons, that of the sessions, the session's name, its tabs, a plus, the room of the island, and four buttons, of which the last is that of the files.
The room takes what is left, and at least a third of the window.
So the tabs end where it begins, and the island cannot reach them.
In a narrow window only the last two of the buttons stay.

- The session's name stays beside the button of the sessions, and the tabs begin where the panes do beside a sidebar at the left.
  A session and its first tab often have the same name, and next to each other they looked like two tabs.
  The tabs begin there without a sidebar too, so calling one moves nothing in the top, unless you made it wider than it is at first.
  Only a narrow window has them follow the name, with a space between.
- A tab is its name, and the open one lies on a round plate, which goes along to the next one.
  The × is there while the tab is pointed at, in space that is always kept for it, so nothing moves.
- Tabs that do not fit are scrolled to, and fade at the end where there are more.
  The open one is always in view, with a little of the one beside it.
- The session's name opens the view from above.
- Where nothing else is in the top, it moves the window.
  A tab, a name or a button never does, although the system would take the window by the upper half of a tab.

## Carrying

A tab and a pane are the same thing in two places, so each becomes the other where it is put down.

- Among the tabs, what is carried is a tab: it is at the pointer, and the others make room for it.
  Where the pointer is in the top but beyond the tabs, it becomes the first or the last one, and is there already.
- Beside a pane, the half it will take is lit.
  A tab brings all its panes along, laid out as they are.
- While the open tab is carried away from the others, the tab beneath it shows, which is the one the user was in before.
  So two tabs someone goes back and forth between come together in one move.
- Another window holds what is carried over it as if it had been picked up there, among its tabs or beside a pane.
  One that shows another session is lit as a whole, since a tab brings its session along.
- Let go outside of every window, it gets one of its own there, and the pointer has that by the tab.
  The last tab of a window stays, as it has that already.
- Escape puts back whatever is dragged, and so does letting go of it where it cannot go.
- The menus of a tab and of a pane's header do the same without a drag, and so does Find.
- What is carried is where it was taken, or its name is at the pointer where it is too large for that.

A card is carried over a board whole, and its place stays, with little of it left there.

- The columns that take it are lit, the one under the pointer most, and the others step back.
  Which those are depends on the card: kalfa has no step from every column to every other one.
- What letting go of it means is said on it, such as "Open it again", since a column's name does not say that.
  Over a column that does not take it, it says where it goes instead.
- Held at the edge of the board, it moves that along to the columns that are out of view.

## The island

It is one thing that changes its shape, and grows from where it was, so you never look for it.
The first of these that applies is what it shows:

| When | Shape |
| --- | --- |
| ⌘K, ⌘P, ⇧⌘F, ⌘R and whatever else is searched or typed | Find: a box, what it finds in groups, and a look at what is behind the chosen row |
| ⌘O | The tools, each with its letter |
| Something has to be known first, such as whether an agent may end, or what becomes of text that cannot be saved | The question, whose first answer Enter takes, unless data would be gone for good with it |
| Remote control is looked for | The code for a phone, or the ways it could come by, which follows along as Tailscale is connected and the phone arrives |
| The daemon is away | A line for as long as it is |
| From above | How many sessions there are, and how to move |
| Something happened | One line for four seconds, with what can be done about it |
| An agent asks | The question, what it is about, and its answers, for four seconds and while it is pointed at |
| An agent is done, or failed | What it said, for four seconds |
| An agent goes on asking | One line, with the first answer and the last |
| It is pointed at | Every agent, with what it says and since when |
| Otherwise | A light for each agent, and how many ask, work and are done |

- It is black in every theme, so its light is a sign and no ground.
  A thin rim of that lies around it: amber while an agent asks, green or red as one is done or fails, red where something would be gone for good, and the accent around what you opened.
- An agent's question is a call: the mark of its session in a ring of amber, who asks and what, and the answers.
- What you type to find something stands on a line of light, which falls from it on what is found.
- It is over the middle of the panes.
  More tabs move it aside, as far as the buttons.
- Only what the user opened lies over the tabs, which fade meanwhile, and dims the window.
- In a narrow room the question goes before the name of who asks.
  In a tight one it says only what is asked, or how many ask, and its card opens below the bar, over the whole width.
- A pointer that moves over it opens it, and one that rests where it grows does not.
  One that comes to an answer in the line of a question opens nothing either, so the answer stays where it is to be clicked.
  Where the card opens below the bar, its room still counts as the island, or it would leave the pointer and close again.
- What happened is whole in its line where there is room, and otherwise opens downwards when it is pointed at.
  Its first line and its button stay where they were, since a button that moves as the pointer comes cannot be clicked.
  In a tight room the card opens elsewhere, so the line leaves the button to it.
- While something is dragged, the pointer goes through it.
- With the sessions in their sidebar it leaves out what agents say, but shows a question while it is pointed at.
- While the user looks for something, it does not burn for those who wait.

## The sidebars

There are two, the sessions and the files, and neither is there until its chord or its button calls it.
The sessions come in at the left and the files at the right, and each goes to the other side when it is dragged there by its header, or by the menu on that.
Two at one side share its column, the sessions above the files.
What is between a sidebar and the panes, or between two of them, is dragged to make them larger and smaller, and a double click gives them their first size back.
The panes always keep some room, so in a narrow window the sidebars are narrower than you made them.

Each window keeps its own, and a new one has them where they are in the window you came from.
They lie on the ground, without a surface of their own.
From above they step aside, since every session is in view then.

### The sessions

- **Sessions**: each is its mark with its name and its branch, and its agents hang from that on a line.
  The marks and the lines say where one session ends and the next begins, so they lie on the glass without a surface of their own.
  One plate lies under the row the user is in, and goes with them to the next.
  An agent that asks has its question there in amber, with the answers.
  After the last one is a row for a new session.
- **All agents**: those that wait for the user first, then those that work, then the idle, each with the mark of its session.
  These are the agents of every window, and going to one goes to its window.

An agent has one line, and a second one only for its own words, so that idle ones take little room.
One that asks has its question and two answers there.
The tools are at the bottom.

### The files

They are those of the session you are in, and change with it, each project with the folders you opened in it.
The file in your pane is the chosen one.
⇧⌘E shows them and takes the keyboard there, and gives it back as it hides them; Escape gives it back and leaves them there.
The button leaves the keyboard where it is.

## Closing

A key or a × that is hit by accident must not end an agent.
So whatever closes a pane, a tab or a session asks first, unless all that closes are terminals at rest: at their prompt, with nothing behind it, or with a program that has ended.

- The question says what ends, and which agents are in the middle of their work.
- Enter agrees only once it has been there for a moment in which nothing else was typed.
  Whoever goes on typing after a wrong key has not seen the question, and their Enter was meant for the agent.
- Closing one of several files in an editor asks nothing, as it is saved and one click away.
  The last one closes the pane, which is asked about.
- Closing a window or quitting ends nothing, and so asks nothing.

## From above

⌘E steps back until every session is a row, with its tabs side by side, and the tab the user came from shrinks into its place.
Arrows and the pointer choose, Enter and a click step in, and Escape goes back.
⌘W closes the chosen tab, and the user stays.

- Below the last session is an empty slot with a plus, titled New session.
  Like every way to a new session, it asks where in the island: the first answer is the user's home, which Enter takes, and the others are projects.
  A project that is a session already says so, since choosing it goes there.
  The home is no project, so choosing it opens another session each time.
- Rows are as high as there is room for, down to a size below which they are scrolled.
  Tabs that do not fit are scrolled to within their row, which then says how many it has.
- Terminals are drawn small, cell by cell, and editors line by line.
  Pages are pictures.
  The other panes show their sign, which says more than they would at that size.
- Terminals keep their columns and rows: from above nothing asks a program for another size.
- Stepping in, the rim of light stays around the pane the user will be in.
  That pane has the keyboard from the first moment, though it is seen only once its picture has grown to its size.

## Motion

Things change their shape and place rather than come and go, on springs.

- A pane that goes to another size gives its content the new one at once and moves only its frame, since a program would otherwise draw itself anew on every frame.
- A motion that runs is left alone unless its goal changes, or it stutters while agents write.
- The box of Find takes letters before it is open, so that none typed after ⌘K is lost.
- **Light says what came from where.**
  A question sends it from its agent to the island, which opens as it comes in.
  Work that is done sends green light up its line to the session, where it ends as a ring, and work that begins sends blue light down.
- As Casterm starts, the panes rise into the glass, and the island opens from its middle.
- What the user types is there at once.
- With the system's reduced motion nothing moves, no light is on its way, and the glass is still.
  *The glass moves* in Appearance stills it alone.

## Tests

- **A test has its sign beside its line.**
  It says that the test can be run, that it runs, or what became of it, and a click runs it again.
  A group and a file are as bad as the worst that is in them.
  A breakpoint in the same line has the place, since a line has one.
- **What went wrong stands where it did**, under the line that says so, until the text is another one.
- **The list opens what failed**, and leaves the rest closed.
  A test that was tried with several values has each of them below it.
- **How it went is said in the island**, unless the list is in view.
  What an agent runs is only its own news.

## Databases

- **Nothing changes in a database unseen.**
  What you write into rows is blue and stays here, and below them is the SQL that would do it, which grows as you write.
  It runs as a whole or not at all, and you can let go of it.
- **Rows are read where they stand.**
  A value that has more than one line, or is JSON, opens below them, with room for all of it.
- **A statement that empties a table is asked about**, since a missing condition looks like any other statement.
- **What agents ask is in the list beside the tables**, each with the rows it got.
  The pane follows them until you choose something yourself.
  One that would change something is above everything else in amber, with its SQL, until you say whether it runs.

## Requests

- **The answer is beside the request.**
  Sending one from the editor opens it there and leaves the keyboard where it is, so one can write, send and look without a hand on the mouse.
- **An answer stays until there is another one.**
  While a request is on its way, what it was answered before is there out of the light, so that nothing flickers and nobody takes the old for the new.
  What comes bit by bit is read as it comes.
- **A request says how it went the last time**, by a sign beside its line and by its status in the list, and the answers before that are a step back.
- **A secret has its name wherever it shows**, also in what was sent, so a screen can be shared.
- **What an agent wants to change elsewhere is in amber above everything else**, with all that would be sent, until you say whether it is.

## Pull requests

- **What waits for you comes before what is only there**: your branch, then what you are asked to review, then your own, then all others.
- **How it stands is one line**: whether it can be merged or what it waits for, who thinks what of it, and what you can do about it.
  Merging asks how, since it cannot be undone, and the way you took last is the first answer.
- **What you wrote and did not send is blue**, as in databases, and stays until you do.
- **What is said about lines stands below them**, and in the conversation it comes with the last of them.
  What is resolved is one line, which opens.
- **Checks open what failed**: the job, the step and the end of what that wrote.
  How they went is said in the island, if they ran as you looked and are out of view by then.

## Containers

- **The project's own come first**, with the Compose files from which nothing runs yet, and then what else is on the same engine.
- **Red is only what needs you.**
  What someone stopped, or what has done its work, is out of the light, whatever its exit code.
  What failed says so with what it wrote last, which goes to an agent with one click.
- **A log stays at its end** until you read further up, and then stays where you read, whatever comes.
  That of a project has what all of its containers write, in the order they do.
- **Data never goes by accident.**
  Before anything is removed, what would go is named, and so is what stays.
  Volumes without a name can go together, as nothing finds them again.
  Any other goes on its own, since it may be all that is left of a project that is only down, and there Enter leaves it.

## Answers from elsewhere

An agent can be answered from wherever the user is: in the island, in the sidebar, on the phone, and by ⌘↩.
That gives the first answer to the question in the user's pane, or else to the one that has waited longest.
It does so where the keys have no meaning yet: they send the selection in an editor and in changes, or the request at the cursor, accept an edit an agent proposes, commit in git, and finish a card on the board.

- Casterm reads the answers off the screen, where the chosen one has a mark before it, and gives one by the keys the user would press.
- Two buttons are shown only where the first answer agrees and the last refuses.
  Any other question shows its answers in their own words, or is answered in its pane, and ⌘↩ goes there rather than taking the first.
- What the agent wants to do is said with the question, as "Do you want to proceed?" alone says nothing.
- A question that has only just come cannot be answered yet.
  Otherwise a key that is held, a double click or a late tap on the phone would approve what the next agent wants, which nobody has read.

## On a phone

The page of remote control has the window's two themes, the dark and the light one, of which it takes the phone's.
A phone has nothing behind its page, so the ground there is the theme's plain one, with its lights.

- **Who waits comes first.**
  The list begins with the questions, each with its answers, and then those who are done or failed, with their last words.
  Who works has a line for what it does now, and who rests has little room.
  The sessions are at the end by their names alone, since most have nothing open but a terminal at rest.
- **What you step into is a page of its own.**
  A card grows into it, and back into its place.
  The phone's own way back, a swipe from its edge, leads there too.
- **A turn is what you said, one line for all the agent did, and its answer.**
  An agent that is done opens where its answer begins.
  While you follow one at work there is every word of it, with a line for the steps between two, and that turn folds only once the next begins.
  What a step did, and a picture it looked at, comes in a sheet from below.
- **What you touch is at the bottom**, where the thumb is: the answers, the field and a terminal's keys.
- **An answer is there in full**, however long it is, or it would be approved unread.
  Where the agent said what each answer means, that stands under it.
- **An agent elsewhere is told of in the island**, for some seconds under the phone's own, and then by a light at the way back.
- **The button that sends is the one that stops** while the agent works and nothing is written, but not in the moment after something was sent, when a second tap meant that.
- **Safari's bars are part of the page.**
  They have the color of what is beside them, and the light from above comes out of the upper one.

## Cost

Measured with 40 terminals in four sessions, in a release build at 1440 by 860 on a screen of twice the density, on an Apple M3.
Each number is the window's thread for one frame.

| Situation | Median | 95 of 100 below |
| --- | --- | --- |
| Three panes, one of which writes without a pause | 1 ms | 2 ms |
| The rim of light goes from pane to pane | 3 ms | 4 ms |
| With the sessions beside the panes | 3 ms | 5 ms |
| Find, with a look at a terminal | 4 ms | 6 ms |
| Stepping back and in | 10 ms | 13 ms |
| From above | 9 ms | 13 ms |

- These are from before the window had glass below it, which the system draws and which is not part of them.
- The files beside the panes as well add about 1 ms.
- A light that breathes is a picture that the scene itself dims, so an agent at work has nothing laid out or painted anew.
- Terminals drawn small are views of their own, which are only drawn again as they change.
- Their letters come in sizes a tenth apart, or each step of a zoom would have to make all of them anew.
