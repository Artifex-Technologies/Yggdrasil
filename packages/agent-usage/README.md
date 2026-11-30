# yggdrasil-agent-usage

A bar add-on for Yggdrasil, one pill: **Agents**. The AI agents on this computer, and how much of Claude's limits is used.
Adapted from Omarchy's agent-usage plugin (robzolkos/omarchy-agent-usage, MIT).

Until 2026-11-28 the limits had a pill of their own beside it ("Claude 27% · 2d 12h"). Two pills for one subject took too
much of a laptop's bar, so the limits are lines of the Agents card now: each window (weekly, 5-hour, model-scoped) with its
value, when it resets, and for the week how far an even pace would be.

The pill itself says what I look at most: the week's usage and the time left until it resets ("81% · 48h"), with a ring for the
busiest limit. When no limit is known (not signed in to Claude Code, or the
reading failed) the pill is the number of agents running ("Agents 2").

The numbers come from Anthropic's usage address, asked with Claude Code's own sign-in (`~/.claude/.credentials.json`): the token
goes only to api.anthropic.com, through curl's standard input (not on a command line), and is never stored or refreshed here.
Answers are cached for four minutes.

    yggdrasil-agent-usage          Claude's limits, readable

## Agents

![The Agents item's card, made-up agents](../../assets/screenshots/agents.png)

`agents.conf` is the item. Its card's title says how many agents run ("Agents (3)") and it has a tab for each AI service:
Claude, Sarina, and one for every other service with an agent here, so the more services are added the more tabs there are
(one service alone needs none). A tab lists that service's agents that run now with their state (working or idle), usage
and reset time where known, and when each last did something; Claude's tab also has Claude's limits, and Sarina has her tab
while she is installed, also when she does not run. An agent that does not run has no row (since 2026-11-30): a conversation
that is restarted leaves its old note behind each time, still looking active through the transcript it shares with the new
one, and the list filled with "stopped" agents that were all the same conversation. Where the rows come from:

- **Claude Code's sessions**, from Claude Code's own notes (`~/.claude/sessions/PID.json`: its status, busy or idle). Only those
  files are read, never the `.key` files beside them, and a session counts as running only while its own process is (the start
  time it noted is checked in `/proc`). The last activity is also the time of its transcript (only the time; nothing in it is
  read). Claude's limits are this add-on's own reading, the four-minute cache above; each limit is also a line of its own under the agents ("Limit · Weekly (7-day)").
- **Sarina and other agents' usage records**, from `sarina fleet-status --json` (Sarina's docs/ECOSYSTEM.md, section 1). That
  text is another program's and is cleaned again here (control, bidi and zero-width characters removed, cut short). A Sarina
  without `--json` leaves those rows out. A record nobody writes any more is no agent that runs.

**The Claude desktop app.** Its tray icon had a menu of its own with the same usage again, so the Agents item stands in for it
(`tray = Claude_status_icon_*` in agents.conf; docs/INTEGRATIONS.md, "Standing in for an app's tray icon"): the panel leaves the
icon out of the tray and puts its entries, Show App, Open Quick Entry and Quit, as buttons on Claude's tab. They are the app's own
menu, read by the panel and pressed through it; this program has no part in them. While the app does not run, Claude's tab has
one button of this add-on's own, Open Claude, which starts it. Nothing is written under the card any more.

It is run when something it reads changes (the folders are watched: Claude Code's notes, the usage records, this add-on's cache,
Sarina's sessions; at most once a minute), every ten minutes otherwise, and every half minute while its card is open. Hide it (or
the usage pill) in Settings > Appearance > Top bar and dock.

    yggdrasil-agent-usage --agents     the JSON the bar reads for Agents
    yggdrasil-agent-usage --act open-app   what the card's one button of its own does: starts the Claude desktop app

### How to start one

The Agents item only shows; it never starts, stops or signals an agent. To start one I use a terminal:

    sarina fleet-launch claude "the task"      # or codex, gemini, ...; prints the plan and asks before it runs

`fleet-launch` shows exactly what it would run and starts it only after a `y` (`--yes` skips only that question); it has no
auto-approve mode, and the agent it starts still asks before acting. It is a command for a person at a terminal on purpose: no button, no model and no bar item can
run it. Every attempt is logged (`~/.local/state/sarina/agent-launch.jsonl`, the prompt only as a hash and a short preview).
Claude Code itself starts as usual with `claude` in a project folder.
