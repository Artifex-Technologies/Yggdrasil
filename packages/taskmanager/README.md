# Task Manager

Yggdrasil's task manager (`yggdrasil-taskmanager`), in the desktop's look (light or dark, the accent color
from Settings). Ctrl+Shift+Esc opens it; pressing it again brings the open one to the front.

| | |
| --- | --- |
| ![The Task Manager, Processes](../../assets/screenshots/taskmanager-processes.png) | ![The Task Manager, a graphics card's page](../../assets/screenshots/taskmanager.png) |
| *Processes: the whole computer in tiles, the programs, and the chosen one at the right.* | *Performance: a graphics card's engines and memory (a made-up AMD card; `scripts/screenshots.sh`).* |

![The Task Manager in a narrow window](../../assets/screenshots/taskmanager-narrow.png)

*A narrow window: the tabs and tiles go sideways, and the chosen program's pane is over the list.*

| Tab | What it shows and does |
|:--|:--|
| Processes | On top a tile each for the processor, memory, disk, network and every graphics card, with the last minute in it; a click opens its page. Beside a card, integrated graphics are called iGPU. Below, apps (a window's process with all its helpers), background processes and the system's, with CPU, memory, disk, network and graphics (GPU, GPU engine, GPU memory) shaded by how busy they are, and what each section uses together. At the right (in a window from about 920 points wide) this computer's parts, or the chosen program with its shares and what can be done with it. In a narrower window the tiles and the tabs go sideways (the wheel, two fingers, a drag), and that pane slides over the programs when one is clicked; its X and Escape put it away. End task, force it to end, suspend and resume, Efficiency mode, bring to front, close its windows, properties, search online |
| Performance | Live graphs over a minute: CPU (overall or each logical processor, and its temperature), memory, each disk (with its temperature, its health, how much of its rated life is used and how long it has run), each network adapter, each graphics card (its engines, memory, sensors and link; the AI models Ollama has loaded) |
| Connections | What every program is connected to (address, port, protocol, status, and what went over it), and below it the open ports: which program waits at which port, and whether only this computer or the network can reach it. A double click, or Go to details, leads to the process |
| App history | Processor time and disk read and written for each app since it started; and, with the record switched on, [what was busy](#what-was-busy) earlier, up to 90 days back |
| Startup apps | Autostart entries and the background services switched on in your account: enable or disable them |
| Users | Who is signed in, with their processor and memory use and apps |
| Details | Every process: PID, status, account, CPU, memory, threads, priority (set it, or Efficiency mode), GPU, GPU engine, GPU memory and shared GPU memory, command line. The switch Tree at the foot puts each process under the one that started it: the triangle, or Left and Right, close and open a branch, and a search shows what it finds with everything above it |
| Services | The system's services and yours: start, stop, restart, start automatically or not |

Run new task starts a program, opens a folder or a web address, with administrator rights when asked (pkexec).

How it reads: a background thread looks at /proc once a second (twice, every 4 seconds or paused, at the foot of the window),
so the window stays smooth; about 3 % of one processor core while it is open, nothing when closed. The graphics cards are asked
only while Processes, Details or Performance shows (see below), the network per process only while Processes shows in a window
that is drawn (not while it is minimized or covered), the connections, services and
sign-ins only while their tab does. Memory is a process's own (resident minus shared), so an app's helper processes add up without counting shared
libraries twice. Another account's processes are ended through polkit (it asks for your password), and ending one that
belongs to the system or the desktop session asks first.

Ideas from [task-manager-for-mac](https://github.com/yatindma/task-manager-for-mac) (MIT, Swift): most of the tabs and the
heat shading; and from [Argus](https://github.com/Ray-lea/Argus) (AGPL-3.0): the tiles over the list and the pane beside it. No
code from either.

`yggdrasil-taskmanager --demo` opens the window with a made-up computer and made-up programs, for pictures; it does nothing to a
program.

## What was busy

App history > What was busy > Keep a record (off until you switch it on) writes down at every full minute how busy the computer was and which
programs used the most, so that you can see later what was busy an hour ago or last night. A click on a bar, or Left and Right, choose the
time. A bar is one minute in the last hour, 2 minutes in 6 hours, 10 in a day, an hour in a week, 4 hours in 30 days and 12 in 90, with
the averages of its minutes; "Look closer" shows its time in shorter bars, down to single minutes. "Since they started", beside it, has what the programs open now have used so far, and
their GPU and GPU memory now.

![What was busy](../../assets/screenshots/taskmanager-history.png)

- **What is written:** the time, the shares of processor and memory, what went over the disks and the network, and by name the 8 programs that used the
  most processor time, and the 5 with the most memory, on the disk, on the graphics card and of its memory. Never a window's title, a command line, a file or an address. (A program's
  name is that of its menu entry, or of its process.)
- **Where:** `~/.local/state/yggdrasil/taskmanager/`, one file a day that only your account can read (the folder's rights are 0700, a file's 0600).
  Nothing leaves the computer. "Delete the record" deletes all of it.
- **How long:** 7 days, or 1, 30 or 90. Older days are deleted by themselves while the record is on; a shorter time takes effect at once, on or off.
- **What it costs:** a user service (`yggdrasil-taskmanager-record`) that sleeps between its looks. Measured on an i9-9900K with an NVIDIA
  card and many programs open: about 30 ms of processor time a minute, two thirds of it for the card, 5 MB of memory, and 400 to 650 bytes a minute,
  0.6 to 0.9 MB a day. At most 28 programs are named a minute, which makes about 2 KB.
- **What it does not see:** what another account's programs, the system's included, read and write on the disk (Linux tells that only to
  root; the number for the whole computer has it). A program that came and
  went within a minute is counted for the one that started it, if that waited for it.
- **Graphics cards:** GPU and GPU memory are there when a card tells them. For AMD and Intel a program's share is the average of the minute; NVIDIA's
  driver tells only the last moments before the look (two seconds). A card that sleeps is not woken: it counts as doing nothing. With two NVIDIA cards
  of which one sleeps neither is asked, as the question would wake both. NVIDIA's library would take 26 MB for good and keep the card open, so a process
  of its own loads it for each look and ends right after.
- It starts with the desktop, and after an update of the package the new program goes on by itself.
- It goes on during a game: a game that stutters is what one wants to look up later ([Game time](../../docs/GAME_TIME.md)).

## Connections

The kernel's own list: the TCP sockets with the same request as below, waiting ones included, and the UDP ones from /proc/net/udp
and udp6. No address is looked up and nothing is sent anywhere, so an address stays a number; the usual use of a well-known port
stands behind it. The Port column says what a connection is for: the other end's port, or, with "here", the port of this computer that the
other end connected to. A port that a program opened for IPv4 and for IPv6 is one line.

- "The network" says that the program takes connections from outside; a firewall may still keep them out.
- Linux tells which program holds a socket only for your own programs. Another account's reads "A program of root", without a PID, and so does one of yours that hides its files, with
  your name.
- Not seen: what a program does in a network namespace of its own (some sandboxes, containers and Limbo's guests), and how much
  went over UDP.

Measured like the graphics below, the page takes 6.6 % of one core with its drawing, and Processes 7.7 % in the same runs.

## Network per process

The Processes tab's Network column is what each process sent and received over the network since the last look, in megabits
per second as on Windows; an app's row adds up its processes. It needs no root and no eBPF:

- The kernel's socket diagnostics (sock_diag netlink, INET_DIAG with INET_DIAG_INFO) list every TCP connection with its
  account, its inode and its byte counters (struct tcp_info: `tcpi_bytes_acked`, what it sent and the other end confirmed,
  and `tcpi_bytes_received`). One request covers IPv4 and IPv6.
- /proc/PID/fd tells which process holds which connection (`socket:[INODE]`). Linux shows that only for your own processes,
  so another account's show a dash (—), not 0; so does one of yours that hides its files (a program that made itself
  undumpable).
- A process's rate is how much its connections' counters grew between two looks; a connection opened in between counts
  whole. After a long gap (another tab was open) the first look starts afresh instead of spreading the gap over now.

Only TCP is counted: Linux keeps no byte counters per UDP socket there, so QUIC (HTTP/3, much of a browser's traffic and
video) and other UDP traffic is not seen; the column's tooltip says so. Connections inside the computer (127.0.0.1, ::1) are
left out, and a program in a network namespace of its own (some sandboxes and containers) is not seen either. The adapters'
totals on the Performance tab count everything.

What it costs: the kernel walks its whole table of connections for the request, whatever few there are: 2.8 ms here (a
table of 524288 entries, sized by the computer's memory; far less on a small machine), so one request covers both address
families. Which process holds a connection is looked up only when a connection of yours shows up that no process is known to
hold, and then only in the processes whose number of open files changed (the size of /proc/PID/fd), with a walk through all
of them at most every 10 seconds; a connection no process shows is not looked for again. Measured on my PC the same way as the
graphics below (headless in cage with software drawing, release build, 30 s on the Processes tab, the share of one core with
the drawing), before and after: 6.8-7.4 % in five runs, 7.1-7.5 % in four.

Tested (`cargo test`, net.rs): tcp_info from a made-up netlink answer (loopback, IPv6, a truncated message, an old kernel's
shorter tcp_info), the rate maths, which process holds which socket on a made-up /proc (a new socket, a hidden process, a long
gap), and the test's own loopback connection in the real dump, with both kinds of request.

## Efficiency mode

As on Windows 11: right-click an app or a process on Processes or Details and tick Efficiency mode. It gets the lowest
processor priority (nice 19) and the idle disk class (`ioprio_set`, IOPRIO_CLASS_IDLE: it reads and writes only when nothing
else wants the disk); on an app, all of its processes of yours. Linux keeps both per thread, so every thread is changed, and
helpers it starts later inherit them. A green leaf and "Efficiency mode" then stand after its name. It is offered only for
your own programs, and not for the desktop's or the system's own processes (the compositor, the panel, sound, dbus, ...),
which would slow everything down.

Turning it off puts back each thread's earlier priority and disk class (kept in the Task Manager's memory per process, its
pid and start time; a helper started since gets its app's). Linux lets an ordinary account lower a priority but raise it again
only as far as the program's "Max nice priority" limit (RLIMIT_NICE, in /proc/PID/limits) allows. Labyrinth OS gives every
session 20 (`/etc/security/limits.d/20-labyrinth-nice.conf`: back down to nice 0, never below), so there turning it off is
complete; a program that had a higher priority than normal before (a renice by root) comes back to normal, and the Task
Manager says so. Elsewhere the limit is usually 0, not at all: then the disk class comes back but the processor priority stays
at nice 19 until the program restarts; the Task Manager reads the limit and asks before turning it on, and says why when it is
turned off.

The leaf is read from the program itself (nice 19 and the idle class, asked only of your processes at nice 19), so it also
shows for one put in Efficiency mode before the Task Manager opened or by something else (`nice -n 19 ionice -c 3`).

Known limitations: what a program had before lives only in the Task Manager's memory; one put in Efficiency mode elsewhere,
or before the Task Manager was last closed, goes back to the defaults (nice 0 where the limit allows, the disk class that
follows the nice). Nice orders a program against the others in its processor cgroup (on systemd all apps share app.slice;
services in other slices are not affected by it), and the idle disk class counts where the disk's I/O scheduler honours
classes (mq-deadline, BFQ; not "none").

Tested (`cargo test`, efficiency.rs) with stand-in `sleep`s the test starts, each given its own limit before it runs (lowering
a limit needs no privilege): under Labyrinth's 20 one goes into Efficiency mode (/proc/PID/stat shows nice 19, `ioprio_get`
the idle class) and all the way back to nice 0 and its disk class, and one that had nice -5 comes back to 0, reported as such.
That one needs a hard limit of at least 20 (`ulimit -Hr`): elsewhere it is skipped with a line, and CI's container has it
(`--ulimit nice=20:20`; `YGGDRASIL_TEST_NICE_LIMIT_REQUIRED=1` turns the skip into a failure). Under 0 the disk class comes
back, the priority stays at 19 and the line says why. A stand-in started at nice 19 comes all the way back under any limit;
the limit, capability and message checks.

## Graphics cards

Each card gets its own entry on the Performance tab ("GPU"; "iGPU" for integrated graphics beside a
card; "GPU 0", "GPU 1" and so on for several cards, by where they sit), with a graph per engine (3D, compute, copy, video encode, video
decode, and the memory controller where the driver says how busy it is), dedicated and shared memory over the minute, then
utilization, memory, temperature, power and its limit, core and memory clock (with the top clock), fan, PCIe link (and on
NVIDIA its traffic), driver and location. Below them, when Ollama runs, the models it has loaded and how much of each sits in
the card's memory (asked from Ollama's own API on 127.0.0.1:11434 every 5 seconds while that page is open; nothing when it does
not answer). Per process (Processes and Details): GPU is its busiest engine's share, GPU engine names that engine ("GPU -
3D"), GPU memory what it holds on the card, Shared GPU what the card holds for it in system memory; Properties adds the graphics
libraries it has loaded (CUDA, Vulkan, OpenGL, OpenCL, ggml, ONNX Runtime, PyTorch, NVENC, VA-API, read from /proc/PID/maps at
most every 30 seconds). A process that holds no card has empty cells, not 0 %.

| Card | Where the numbers come from |
|:--|:--|
| NVIDIA | NVML (libnvidia-ml.so.1), opened with dlopen the first time a tab needs it and kept; queries only, through a binding of its own (`src/nvml.rs`) that has no set function at all. Per process: the running-process lists (card memory) and the utilisation samples (3D/compute, encoder, decoder share). The open kernel driver lists every program that holds the card as a compute process (the compositor, browsers, editors), so the lists are read as "holds the card" and the engine comes from the samples. Temperature, power, clocks, fan and link are read every 2 seconds (each costs the driver 1-3 ms), the top clocks once, PCIe traffic only while the card's page is open (the driver measures 20 ms for it). Its DRM node writes no usage stats (checked on driver 620), so no fdinfo is read for it. |
| AMD (amdgpu) | The driver's files: gpu_busy_percent, mem_busy_percent, VRAM and GTT used and total, the top clocks from pp_dpm_sclk/mclk; hwmon for temperature, power and cap, clocks, fan. Engines and per-process numbers from DRM fdinfo (below). |
| Intel (i915, xe) | Frequencies from the card's files (gt_act_freq_mhz, or tile0/gt0/freq0 on xe), local memory on a card that has its own, hwmon on a card (energy, so power is the difference of two readings), the processor's graphics power domain (RAPL "uncore") on an integrated chip when the system lets everyone read it (it usually does not). Engines and memory from DRM fdinfo. |
| Others (panfrost, panthor, v3d on a Raspberry Pi, ...) | DRM fdinfo only. |
| None, or a virtual machine's adapter | Not listed: a card is shown only when something about it can be read. |

DRM fdinfo (the kernel's Documentation/gpu/drm-usage-stats.rst): each open /dev/dri file of a process tells its busy time per
engine (or busy and total cycles), engines counted together (capacity) and memory per region (resident where given). The share
is the busy time between two looks over the time between them; the same client under two descriptors (drm-client-id) counts
once. Which processes hold such a file is found once per process and looked for again only when its number of open files
changes (the size of /proc/PID/fd), so a look reads fdinfo only for the few processes on a card. Linux shows another account's
files only to root, so on these cards the engines and per-process numbers are your own programs', and the page says so.

Measured on my PC (RTX 2080 Ti, open driver 620; headless in cage with software drawing, release build, two runs of 30 s per
tab, the share of one core including the drawing), before and after: Processes 5.9-6.0 % and 6.3 %, Details
7.2-7.3 % and 7.4-7.5 %, Performance 7.0 % and 6.6-6.7 % (before, counting the nvidia-smi it started every 2 seconds; now the
card is read every second), a card's own page 6.6 %. The graphics look itself costs about 3 ms of CPU on Processes and Details,
and on Performance about 2.5 ms plus 7 ms every 2 seconds for the slow numbers. libnvidia-ml adds about 26 MB to the program
once loaded (the driver's own cost, as for Settings' power helpers).

Tested on: NVIDIA here. AMD and Intel only with the kernel documentation's examples and files laid out like their drivers'
(`cargo test`: drm.rs and gpu.rs); not on such hardware.

Ideas for the graphics part from [gputaskman](https://github.com/shanselman/gputaskman) (MIT, Python): per-process engines and
memory, runtimes from mapped libraries, Ollama's loaded models; no code from it.
