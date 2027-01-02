# The words in our apps

How a text that a person sees is written: windows, buttons, notifications, settings, error messages, and what a screen reader says. When in doubt, write what macOS or Windows would say there.

## The rules
1. **Say what happened and what to do next.** Leave out how it works inside, and say nothing twice. If the title says it, the text below doesn't.
2. **Keep it short.** A title is a few words without a period. The text below is one or two sentences.
3. **Write as people talk.** Use contractions (can't, isn't, you'll). Read the sentence aloud: if nobody would say it, rewrite it.
4. **Use "you" and "your computer".** Not "the computer", "this computer", or "I".
5. **Put no verb after an app's name.** "Files is" reads as a mistake and "Files are" as something else. Write "Waiting for Files" or "Couldn't open Files".
6. **A button says what it does**: "Restart", "Delete", "Turn on". Not "OK" or "Yes" when there's a verb for it. The title of its question uses the same verb.
7. **An error starts with what didn't work**: "Couldn't save the file". Then the reason, when it's known, and what to try. No blame and no "please" or "sorry".
8. **A setting is named after what it does when it's on.** Its second line is only there when the name isn't enough.
9. **Sentence case** everywhere: "Restore points", not "Restore Points". Names of our apps keep their capitals.
10. **American spelling**, and the Oxford comma.
11. **Put a name from outside in quotation marks only when it could be read as part of the sentence**: Restart into “Before an update”?
12. **Percent without a space**: "80%", also in what a screen reader says and in notifications.
13. **Dates as the region writes them**: "Friday, January 1, 2027" and "Jan 1" in the United States and the other places that put the month first, "Friday, 1 January 2027" and "1 Jan" elsewhere. `yggdrasil_conf::dates` has the patterns, so no app writes its own. The time follows the 12- or 24-hour clock that the person chose: "Jan 1, 2027, 19:10" or "Jan 1, 2027, 7:10 PM". One exception: a list of log entries, and the details of one entry, keep "2026-11-30 02:30:01", because a log is compared and copied.
14. **How long ago**: "just now", "5 min ago", "1 hour ago", "3 hours ago", "yesterday", then the date. `yggdrasil_conf::dates` has this too.
15. **Three dots are one character**: "…", never "...". A button or menu entry ends in "…" only when something more is asked before it happens: "Add a printer…", but "Restart".
16. **Periods in a line of help**: two sentences both end with a period; a single one has none. What to do after an error can end in a command, so it stands on a line of its own without a period.

## One word for one thing
| Write | Not |
|---|---|
| app | program, application |
| restart, shut down, log out, sleep | start anew, switch off, sign off, suspend |
| sign in, log out, login screen (your computer) | log in, log on, sign out |
| sign in, sign out (an online account or a service, like Proton Drive) | log in, log out |
| turn on, turn off | switch on, enable, activate |
| install, update, remove | put in, renew, take off |
| restore point | older version, snapshot, earlier state |
| administrator | root, superuser |
| password | passphrase, secret |
| couldn't | failed to, was refused, was not able to |
| isn't responding | does not answer, is silent |
| finished | done, over, at its end |
| connect, disconnect (a cloud drive) | mount, unmount |
| Refresh | look again, reload |
| folder | directory |
| choose, select | pick, mark |
| Win, the key ("Win + S") | Super, Meta, Windows key |
| CPU | processor |
| kbps, Mbps | Kbps, kbit/s |
| screen | output, monitor, display (except "Displays" in Settings) |

A technical word stays where the person needs it to look something up: the name of a package, a command to copy, "Secure Boot", "VPN".

## Before and after
| Before | After |
|---|---|
| A program is still busy. Files keeps the computer on: "Copying 3 files". The computer restarts when it is done. | Waiting for Files. Copying 3 files. Your computer will restart when it's finished. |
| The system does not answer. | The system isn't responding. |
| Restarting now can leave this computer unable to start. | If you restart now, your computer might not start again. |
| An administrator has to allow that. | This needs an administrator. |
| Restart was refused | Couldn't restart |
| You are in an older version | You're using a restore point |

## What isn't covered
Log lines, comments in the code, and the text of other people's programs. A text that another program of ours reads (a contract, [CONTRACTS.md](CONTRACTS.md)) is changed on both sides at once.
