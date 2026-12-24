# ms5linux

![The ms5linux desktop with Tsukiyo and the red moon](docs/images/tsukiyo.png)

ms5linux is an operating system written from scratch. The boot loader, kernel, drivers, filesystem, shell, desktop, fonts and icons all come from this repository. The running system contains no external library.

The goal is a daily driver with a quiet black and red desktop, its own productivity tools, Linux, Windows and macOS programs, and messages between nearby computers when the Internet is down. Today it is an experimental system for virtual machines. This page is the manual for what works now. [The specification](SPEC.md) describes where it is going.

**Use it only in a disposable virtual machine.** The images are unsigned and have been tested on one computer with VirtualBox 7.2.24.

## Contents

- [What works today](#what-works-today)
- [Start in five minutes](#start-in-five-minutes)
- [Desktop manual](#desktop-manual): [windows](#windows-taskbar-and-launch-menu), [backgrounds](#backgrounds), [Files](#files), [Notepad](#notepad), [Terminal](#terminal), [programs](#linux-windows-and-macos-programs), [Virtual Machines](#virtual-machines), [Calculator](#calculator), [Settings](#settings-and-accessibility), [Task Manager](#task-manager), [crashes](#when-something-crashes)
- [Shell manual](#shell-manual): [first steps](#first-steps), [folders](#folders-and-files), [text](#text-and-pipelines), [trash and checks](#trash-find-and-checks), [programs](#programs), [settings files](#settings-files), [text console](#text-console)
- [Keyboard reference](#keyboard-reference)
- [Disks, backups and recovery](#disks-backups-and-recovery)
- [How the system works](#how-the-system-works)
- [Speed](#speed)
- [Build and test](#build-and-test)
- [Map of the repository](#map-of-the-repository)
- [Troubleshooting](#troubleshooting)
- [Limits](#limits)
- [Reference](#reference)

## What works today

- **A graphical desktop** with overlapping windows, a taskbar, live previews, snapping, a launch menu with search, and eight applications. Everything works with the mouse or with the keyboard alone.
- **Folders and files** in a crash-safe filesystem. A change is on the disk completely or not at all, and every block carries a checksum.
- **A shell** with pipelines, wildcards, name completion and more than 50 commands.
- **A terminal that programs can draw on.** Sixteen colors, bold and underlined letters, frames whose lines meet, a cursor that goes anywhere and a second screen for programs that take the whole window. Vim, nano, `less` and the colored prompt of Python work in the Terminal window and in the text console.
- **Three ways to run it**: a live ISO that keeps everything in memory, a ready disk that keeps your files, and an installer for an empty virtual disk.
- **Recovery** with a rescue ISO and with tools on the host that read, check and repair a stopped disk.
- **Programs made for other systems.** Command-line programs for Linux, Windows and macOS run as they are, each in its own protected memory. Linux programs start other programs and use threads, signals, clocks, pipes and shared libraries: the unchanged Bash, Python, SQLite, Vim and Go programs work. Ctrl+Z pauses a program, and `fg` and `bg` take it up again.
- **Virtual machine plans** that you create and review in the guest and turn into stopped machines on the host.

Not there yet: login and accounts, permissions, encryption, sound, network, printing, a browser, a screen reader, running virtual machines from the desktop, and foreign programs with windows or networks. [Limits](#limits) has the full list.

## Start in five minutes

You need a 64-bit PC with VirtualBox 7.2 and 2 GB of free memory.

1. Build the system and the playtest folder. If `deploy/` already contains one, skip this step.

   ~~~powershell
   python tools/build.py
   python tools/deploy.py
   ~~~

2. Open `deploy/ms5linux-live-HASH/ms5linux-live-HASH.vbox` in VirtualBox and click **Start**. The desktop appears after a few seconds. Your mouse moves in and out of the window freely.
3. Follow `PLAYTEST.txt` in the same folder. The tour takes about ten minutes.

Prefer your own machine? Attach `deploy/ms5linux-playtest-HASH.vdi` to SATA port 0 of a machine with EFI, I/O APIC and at least 1 GB of memory. The folder holds two machines with the same system:

| Machine | Behavior |
| --- | --- |
| `ms5linux-live-HASH.vbox` | Boots the ISO. Files live in memory and are gone after shutdown. |
| `with-disk\ms5linux-disk-HASH.vbox` | Installed on a 64 GiB virtual disk that starts at about 10 MB. Your files stay. |

Keep the folder together. Windows may keep the Windows key and Alt+Tab for itself. Click inside the machine first, or use VirtualBox's **Input > Keyboard** menu.

## Desktop manual

### Windows, taskbar and launch menu

![The launch menu](docs/images/menu.png)

- Open the **launch menu** with the dragon button, the Super key (the Windows key) or Ctrl+Esc. Type a few letters to search and press Enter.
- **Move** a window by its title. **Resize** it at any edge. Double-click the title to maximize.
- **Snap** by dragging a title to the left, right or top edge, or with Super and an arrow key.
- **Switch** with Alt+Tab or the taskbar. Hover over a taskbar icon to see a live preview.
- **Super+D** or the right corner of the taskbar shows the desktop. Right-click the desktop for shortcuts.
- The small moon beside the clock shows the phase of **tonight's moon**.

The first start opens **Welcome**, with the shortcuts and three things to try:

![The desktop with its welcome window](docs/images/desktop.png)

Type in the launch menu to search:

![Searching in the launch menu](docs/images/menu-search.png)

**Shut down** asks first and writes everything to the disk:

![The question before shutting down](docs/images/power.png)

![Two windows side by side](docs/images/snapped.png)

![Switching windows with live previews](docs/images/switcher.png)

### Backgrounds

Three anime characters watch over the desktop, each under another moon. **Tsukiyo**, the moonlit night, is the mascot and greets you at the first start. **Akane** is a witch of the red crescent.

![Akane, a witch under a red crescent](docs/images/akane.png)

**Mikazuki** guards a moon shrine and looks back from an eclipse.

![Mikazuki before an eclipse](docs/images/mikazuki.png)

Without a character: the **Dragon** with its pearl, the moon in its **Circle**, the **Phases** of a month and **Plain black**.

![The dragon holds a pearl before the red moon](docs/images/dragon.png)

![The moon in a circle of phases and stars](docs/images/circle.png)

![The month in one line](docs/images/phases.png)

- Right-click the empty desktop and choose **Next background** to try them one after another.
- Open **Settings** to choose one from small previews and keep it. **Every hour** lets the three characters take turns.

The characters, the dragon and the moon are original pictures, made for ms5linux with an image model from [our own descriptions](desktop/art/README.md). The system reads them with its own JPEG decoder and scales them to your screen. The emblem of the system, a dragon that bites its tail around the crescent moon, comes from such a picture too. It is stored as two masks, so the desktop and the text console draw it sharply at any size. Icons and the phases are painted from shapes.

### Files

![Files with folders and a text preview](docs/images/files.png)

Files browses your home folder, the trash and the system's settings files. Select an item to see its size, date and the beginning of its text on the right.

| To do this | Use |
| --- | --- |
| Open a folder or file | Double-click or Enter |
| Go back, forward, up | Alt+Left, Alt+Right, Backspace |
| New folder, new note | Ctrl+Shift+N, Ctrl+N |
| Select several items | Ctrl or Shift while clicking, Ctrl+A |
| Move | Drag onto a folder, or Ctrl+X and Ctrl+V |
| Copy | Drag with Ctrl held, or Ctrl+C and Ctrl+V |
| Duplicate | Ctrl+D |
| Rename | F2 |
| Move to the trash, delete for good | Delete, Shift+Delete |
| Undo the last move, rename or delete | Ctrl+Z |
| Type a path | Ctrl+L |
| Show or hide the details | Ctrl+I |

![The menu of a file](docs/images/files-menu.png)

**Search** with Ctrl+F. It looks at names and inside text files, from the current folder down. Press Down to go to the results and Esc to clear the search.

![Searching names and contents](docs/images/search.png)

**The trash** remembers where each item came from. Select it and click **Restore**. **Empty trash** deletes everything for good.

![An item in the trash](docs/images/trash.png)

If a name is already taken, Files asks whether to keep both, replace, skip or cancel, for one item or for all of them. Folders are never replaced.

![A name that is already taken](docs/images/clash.png)

A **program** made for Linux, Windows or macOS starts with a double-click. See [programs](#linux-windows-and-macos-programs).

**System** on the left shows up to 32 small settings files. **Earlier versions** there brings back what the last change replaced.

### Notepad

![Find and replace in Notepad](docs/images/notepad.png)

Notepad edits text files of up to 4 MB.

| To do this | Use |
| --- | --- |
| Save, save as | Ctrl+S, Ctrl+Shift+S |
| New note, open | Ctrl+N, Ctrl+O |
| Find, find and replace | Ctrl+F, Ctrl+H |
| Next match, previous match | Enter, Shift+Enter in the search field |
| Undo, redo | Ctrl+Z, Ctrl+Y |
| Leave the text with the keyboard | Esc, then Tab |

- Unsaved text goes to a draft every few seconds. After a crash or power cut Notepad offers it again.
- If another program changed the file, Notepad asks before it replaces those changes.
- Windows line endings and byte order marks stay as they were.
- **Fixed** and **Text** switch between letters of equal and of natural width.

![The dialog that opens a file](docs/images/open.png)

### Terminal

![The shell in a window](docs/images/terminal.png)

Terminal shows the same shell session as the full-screen text console. The [shell manual](#shell-manual) explains the commands. `open NAME` shows a file or folder in its window. Ctrl+V pastes the first line of the clipboard.

![Older lines in the Terminal window, with the bar at the right edge](docs/images/scrollback.png)

The last 1024 lines that left the top are kept. Turn the wheel, drag the bar at the right edge, or hold Shift and press Page Up or Page Down. New output does not move the lines that you read, and typing returns to the newest line. `clear` drops the kept lines with the screen.

![Colors, frames and text that the cursor placed](docs/images/colors.png)

Programs can do here what they do in the terminal of any other system. Type `Programs/hello-linux colors` to see it. The samples for Windows and macOS print the same card.

- **Colors and letters.** Sixteen colors in the tones of the desktop, bold and underlined letters, and letters with ink and paper swapped. A program that asks for one of 256 colors, or for a color by its parts, gets the nearest of the sixteen.
- **Frames.** Lines, corners, blocks and shades are drawn from edge to edge of a letter, so the lines of a frame meet at every text size.
- **The whole window.** A program can send the cursor anywhere, erase and scroll parts of the window and switch to a second screen. When it ends, the lines from before are back. Editors and viewers work this way. The wheel presses their arrow keys, so it scrolls in `less` and Vim.
- **Keys.** The cursor keys, Home, End, Insert, Delete, Page Up and Page Down reach the program.
- **Size.** A program knows the columns and rows of the window and hears when you change them.
- **A terminal that stays usable.** Before every prompt the shell ends what a program left behind, such as colors or a hidden cursor, also when the program crashed.

![Vim edits a file in the Terminal window](docs/images/editor.png)

![After Vim and htop: the lines from before are back, Python colors what you type](docs/images/session.png)

![htop lists the programs with the processor time that each of them had](docs/images/htop.png)

The three pictures above come from a disk with packages of Alpine Linux, which the [next chapter](#linux-windows-and-macos-programs) explains. The same works in the [text console](#text-console). What is missing: the pointer inside programs, slanted and blinking letters, and letters that are two cells wide. Over the serial line a program writes text only.

### Linux, Windows and macOS programs

![Programs made for three systems in one terminal](docs/images/programs.png)

ms5linux runs complete command-line programs of other systems as they are: ELF files for Linux, `.exe` files for Windows and Mach-O files for macOS, all for x86-64. Nothing is emulated and no foreign system is inside. The kernel reads the three formats and answers the calls itself.

- Double-click a program in Files, or type its path in Terminal, such as `Programs/hello-linux` or `./tool.exe "two words"`. A program in `/home/Programs` or in a `bin` folder of `/home/Linux` starts by its name alone.
- Programs join pipelines with the commands of the shell and with each other: `Programs/hello-linux one | grep one`, `cat name.txt | Programs/hello-macos`, `jq . data.json > pretty.json`.
- **Ctrl+C** stops what runs in front. If a program fails, only that program ends, and the shell says why. [Task Manager](#task-manager) lists every program and ends the one you select.
- **Ctrl+Z** pauses what runs in front and gives you the prompt back. `fg` goes on with it, `bg` lets it run on behind the prompt, and `jobs` lists what is paused or runs behind. [Pausing and resuming](#pausing-and-resuming) shows it.
- Linux programs start other programs, run threads, catch signals, set alarms and clocks, and talk through pipes. A text file that begins with `#!` runs with the interpreter that it names.
- Linux shells such as Bash pause and resume their own commands: they put each command into a job, give it the keyboard and hear when it halts.
- They [color their text and draw the whole window](#terminal), so editors such as Vim and nano work.
- They find each other in `/proc`, as on Linux: every program and thread with its state, memory, arguments and processor time. `ps`, `top` and htop show them.
- A program sees your home folder and the terminal, nothing else of the system.
- What such a program writes is collected for up to a second and saved as one change, or at once when the program asks for it (`fsync`, `sync`) or ends. Each change still arrives completely or not at all. Commands of the shell save at once, as before.
- `/home/Programs` holds one small sample for each system. They greet you, use files and memory, and can crash on request: try `Programs/hello-linux crash`, `divide`, `loop` or `memory`.

![Files shows what a program was made for](docs/images/program.png)

**Programs of a Linux distribution**

Most programs of a distribution need shared libraries and the usual folders: `/bin/sh`, `/usr/lib`, `/etc`. ms5linux keeps them in `/home/Linux`. A Linux program sees that folder as `/` and your files as `/home`. The kernel makes up `/proc` and `/dev`.

~~~powershell
python tools/deploy.py --linux bash python3 sqlite lua5.4
~~~

This fetches the packages from Alpine Linux 3.25 with everything they need, checks Alpine's signature on the index and the checksum of every package, and writes `deploy/ms5linux-playtest-HASH-with-bash-python3-sqlite-lua5.4.vdi`. Attach it like the playtest disk. `bash`, `python3` and `sqlite3` then start by name in Terminal:

~~~text
~ ms5> python3 -c 'import json, hashlib; print(json.dumps({"sum": hashlib.sha256(b"x").hexdigest()[:8]}))'
{"sum": "2d711642"}
~ ms5> bash -c 'diff <(echo a) <(echo b) || echo differs'
--- /dev/fd/63
+++ /dev/fd/62
@@ -1 +1 @@
-a
+b
differs
~~~

ms5linux contains none of these programs and none of their code. They are downloads that you choose.

**What has been tested**

| Program | Made for | Result |
| --- | --- | --- |
| `hello-linux`, `hello-windows.exe`, `hello-macos` | Linux, Windows, macOS | Arguments, keyboard, files, 48 MB of memory, pipelines, exit codes and four kinds of crashes work. The same `.exe` runs on Windows 11 |
| `tools/programs_smoke.py` checker | Linux | 164 of 164 checks of files, folders, memory, time, rights, pipes, child processes, threads, signals, clocks, the terminal, `/proc` and jobs that halt and go on pass |
| BusyBox 1.38.0 of Alpine Linux | Linux | Shell scripts with pipes, loops, traps, background jobs, `timeout`, `gzip` and `zcat`, `tar`, `find`, `awk`, `sed`, `xargs`, `ps`, `free`, `df` and `dd` |
| Bash 5.3.9 of Alpine Linux | Linux | Arrays, brace expansion and `<(...)`. Ctrl+Z, `jobs`, `bg` and `fg` of Bash itself work on the commands that it starts |
| Python 3.14.11 of Alpine Linux | Linux | `json`, `hashlib`, `subprocess`, `threading`, `tempfile` and `sqlite3`. The prompt colors what you type |
| SQLite 3.54.1 and Lua 5.4.9 of Alpine Linux | Linux | Tables in a file, queries, scripts. `.mode box` draws tables with frames |
| Vim 9.2, GNU nano 9.4 and `vi` of BusyBox, from Alpine Linux | Linux | Open a file, type, save and leave. They draw the whole window and give it back. Vim pauses with Ctrl+Z and draws itself again after `fg` |
| `less` 710 and `top` of BusyBox, from Alpine Linux | Linux | Page through a file, watch the programs that run |
| htop 3.5.3 of Alpine Linux | Linux | Lists programs and threads with their memory, state and processor time. The meters follow a busy program |
| [yq](https://github.com/mikefarah/yq) 4.55.1 and [fzf](https://github.com/junegunn/fzf) 0.76.0, official builds in Go | Linux | Read YAML, write JSON, filter lists. Go starts several threads |
| [BusyBox](https://busybox.net) 1.35.0, [jq](https://jqlang.github.io/jq/) 1.7.1 and [ripgrep](https://github.com/BurntSushi/ripgrep) 14.1.1, official static builds | Linux | Commands, JSON and searching in files |

All of them are unchanged downloads from their projects. They only served as tests and are not part of ms5linux.

**What does not work yet**

- Networks and sockets, graphics, windows and sound.
- Programs that need more of `/proc` than the system makes up: the list of programs and threads with their state, memory, time and arguments, and the load, memory and processor of the system. There is no `/sys`.
- Installing packages from inside the system, because that needs a network. Packages come onto a disk with `tools/deploy.py --linux`.
- Windows programs that use the C runtime library or open a window, and ordinary macOS programs, which need Apple's libraries. They are refused with a message, or the first missing function is named.
- Programs for ARM or 32-bit processors.

To bring your own programs, put them into a folder on the host and build a disk that contains them:

~~~powershell
python tools/deploy.py --add C:/path/to/folder
~~~

This writes `deploy/ms5linux-playtest-HASH-with-folder.vdi`. Attach it like the playtest disk and find the files in `/home/Programs`. Both options can be combined. The technical side is in [the design](design.md#programs-of-other-systems).

### Virtual Machines

![A machine plan](docs/images/machines.png)

Create, edit and delete plans for virtual machines: name, processors, memory, and a dynamic, fixed or installer disk or a live ISO. The window checks limits and shows how much space a disk needs at first and at most.

**Start** is not available yet, because ms5linux cannot run guests by itself. The [host tools](BOOT.md#guest-vm-plans) turn a plan into a stopped machine.

### Calculator

![An exact decimal result](docs/images/calculator.png)

**Standard** computes in decimal with 32 digits, so `0.1 + 0.2` is exactly `0.3`. **Programmer** works with 64-bit numbers in hexadecimal, decimal, octal and binary. Type on the keyboard or click.

![A number in four bases](docs/images/programmer.png)

### Settings and accessibility

![Appearance settings](docs/images/settings.png)

- **Appearance** has an interface size from 100 to 200 percent, the [backgrounds](#backgrounds) with previews, high contrast, desktop icons and seconds in the clock.
- **High contrast** keeps the colors of the system and leaves out everything in between: white text and lines on pure black, and a bright crimson for what is active. Every text differs from its background at least seven to one.
- **Pointer** has speed and swapped buttons. **Keyboard** has US, UK, Dvorak, Greek and Korean layouts.
- **Storage** shows the space under `/home`. **Check every file** compares all contents with their checksums.
- On an installed disk, **Start with the desktop** opens the desktop at every boot.
- Changes apply at once. **Save settings** keeps them in `desktop.cfg`.

![Pointer settings](docs/images/pointer.png)

![Keyboard layouts and shortcuts](docs/images/keyboard.png)

High contrast at 150 percent:

![High contrast at a larger size](docs/images/contrast.png)

![Storage after a check of every file](docs/images/storage.png)

![About this system](docs/images/about.png)

Tab, Shift+Tab, Enter, Space and Esc reach and use every control. Focus always has a visible ring.

### Task Manager

![Processor, memory, the programs and devices: one program works, one is paused](docs/images/monitor.png)

Task Manager draws processor and memory use and lists every program that runs, with its memory and whether it works, waits or is paused. Select one and click **End task** to stop it. Next to the list are uptime, device interrupts and lost input events. **Ctrl+Shift+Esc** opens it from anywhere.

### When something crashes

A crash of the desktop does not take the system down. The text console returns, your files stay, and `desktop` or F7 starts the desktop again. Notepad then offers the draft.

![Notepad offers unsaved text after a crash](docs/images/recover.png)

Try it: type something into a new note, wait ten seconds and run `probe-desktop` in Terminal. That command crashes the desktop on purpose.

## Shell manual

### First steps

The prompt shows the current folder. A tilde stands for `/home`, where your files live.

- Press **Tab** to complete a command or name.
- **Up** and **Down** bring back earlier commands. Left, Right, Home, End and Delete edit the line. Ctrl+U clears it.
- Put names with spaces in quotes, or write a backslash before each space.
- `*` and `?` match any names, except hidden ones that start with a dot.
- `help` lists every command.

### Folders and files

~~~text
~ ms5> mkdir -p Work/2027
~ ms5> cd Work/2027
~/Work/2027 ms5> write "first note.txt" Rent 900
~/Work/2027 ms5> append "first note.txt" Food 300
~/Work/2027 ms5> append "first note.txt" Books 45
~/Work/2027 ms5> cat "first note.txt" | sort > sorted.txt
~/Work/2027 ms5> ls -l
2026-12-23 01:54            27  first note.txt
2026-12-23 01:54            27  sorted.txt
~/Work/2027 ms5> cd
~ ms5> tree Work
/home/Work
  2027/
    first note.txt
    sorted.txt
~~~

| Command | What it does |
| --- | --- |
| `pwd`, `cd FOLDER`, `cd` | Show the current folder, enter one, go home |
| `ls`, `ls -l`, `ls -a` | List names, with sizes and dates, with hidden files |
| `tree`, `tree FOLDER` | Show folders inside folders |
| `mkdir -p A/B`, `rmdir A` | Create folders, remove an empty one |
| `touch FILE` | Create an empty file |
| `cp FROM TO`, `mv FROM TO` | Copy, move or rename. `-f` replaces an existing file |
| `rm FILE`, `rm -r FOLDER` | Delete for good |
| `write FILE TEXT`, `append FILE TEXT` | Save one line, add a line |
| `open NAME` | Show a file or folder on the desktop |

### Text and pipelines

Connect commands with `|` and save their output with `>` or `>>`.

~~~text
~/Work/2027 ms5> cat "first note.txt" | awk '{sum += $2} END {print sum}'
1245
~/Work/2027 ms5> wc sorted.txt
3 lines, 6 words, 27 bytes
~~~

| Command | What it does |
| --- | --- |
| `cat FILE ...`, `head -n 5 FILE`, `tail -n 5 FILE` | Print files, their first or last lines |
| `wc FILE` or `wc -l`, `-w`, `-c`, `-m` | Count lines, words, bytes and characters |
| `grep TEXT FILE`, `grep -v TEXT`, `grep -x TEXT` | Matching lines, other lines, whole-line matches |
| `sort`, `sort -n`, `-r`, `-u` | Sort by text or number, reversed, without repeats |
| `uniq`, `uniq -c`, `-d`, `-u` | Join equal neighbors, count them, only repeated, only single |
| `cut -c 1-5`, `cut -f 2 -d ,` | Take characters or fields |
| `sed s/old/new/g` | Replace text |
| `paste -s -d ,` | Join all lines into one |
| `awk '{print $1,$NF}'`, `awk -F, '{print $2}'` | Print fields |
| `awk '{sum += $1} END {print sum}'` | Add up a column |
| `ls \| xargs cat`, `xargs sort`, `xargs du` | Run a command on the listed names |

A pipeline handles up to 4 MB of text and any number of lines.

### Trash, find and checks

~~~text
~ ms5> find rent
Documents/Shell commands.txt
Work/2027/first note.txt
Work/2027/sorted.txt
~ ms5> trash Work/2027/sorted.txt
~ ms5> trash
9  /home/Work/2027/sorted.txt
~ ms5> trash restore 9
~ ms5> check
every checksum matches
~~~

- `find TEXT` searches names and contents from the current folder down. `find FOLDER TEXT` starts elsewhere.
- `trash NAME` moves an item to the trash, `trash` lists it, `trash restore NUMBER` brings one back and `trash empty` deletes them for good. `rm` skips the trash.
- `stat NAME`, `du` and `df` show details, folder sizes and free space.
- `check` reads every file and names the first damaged one.

### Programs

~~~text
~ ms5> apps
calc
wc
grep
vmem
ms5p
~ ms5> calc 6 * 7
42
~~~

#### Pausing and resuming

![A paused program goes on behind the prompt](docs/images/jobs.png)

**Ctrl+Z** pauses the Linux, Windows or macOS program in front. The shell keeps it under a number and shows its prompt again. The program keeps its memory and its open files, and uses no processor time while it is paused.

~~~text
~ ms5> Programs/hello-linux count
Counting to eight billion. Ctrl+Z pauses me.
1 billion
^Z
[1] paused: Programs/hello-linux count
    fg goes on with it, bg lets it run behind the prompt
~ ms5> jobs
[1] paused   Programs/hello-linux count
~ ms5> bg
[1] runs behind the prompt: Programs/hello-linux count
~ ms5> 2 billion
3 billion
4 billion
5 billion
6 billion
7 billion
8 billion
Counted to eight billion.

[1] done: Programs/hello-linux count
~ ms5>
~~~

| Command | What it does |
| --- | --- |
| `jobs` | Lists the commands that are paused or run behind the prompt, with their numbers |
| `fg`, `fg 2` | Goes on with the newest command, or with number 2, in front. It gets the keyboard and the terminal back as it left them, so an editor draws itself again |
| `bg`, `bg 2` | Lets it run on behind the prompt while you type other commands |

- Before a prompt the shell says what happened behind it: `[1] done`, `[1] ended with exit code 3`, or `[1] paused` when a program behind the prompt wanted to read the keyboard or to take over the window, as an editor does. `fg` gives it both.
- To end a paused command, bring it back with `fg` and press Ctrl+C, or select it in [Task Manager](#task-manager), where it is marked **Paused**, and click **End task**.
- Text of a program behind the prompt appears where the cursor is, as in other shells.
- Up to eight commands can wait. With eight, Ctrl+Z says so and the command runs on. Several programs with `|` between them are one command and pause together.
- A command cannot be paused while the shell waits for its text: `program > file`, or `program | sort`. Ctrl+Z says so and the command runs on. Ctrl+C still stops it.
- `fg %2` means the same as `fg 2`, as other shells write it.
- `shutdown` ends paused commands with everything else. What they had written is saved first, and while they run behind the prompt it is saved within a second.
- In Bash, the same keys and commands belong to Bash and work on what Bash started.

`pair PROGRAM ... | PROGRAM ...` runs two programs side by side in separate address spaces. `mem`, `irqs` and `ticks` show free memory, interrupts and the timer. `trace` lists every call of the Linux programs that run after it on the serial line, with the names of the files and the answers, until you type it again. That shows what a program misses when it gives up without a word. [Add your own program](BOOT.md#adding-a-native-program) to a new disk without rebuilding the kernel.

### Settings files

The top folder `/` keeps up to 32 files of 240 bytes each, such as `desktop.cfg` and machine plans. Type `cd /` to work with them. They have their own small tools:

- `new NAME`, `edit NAME` edit one line. F6 or `files` opens a browser with search.
- `previous NAME`, `changes`, `restore`, `revert` and `rollback` compare with and return to the state before the last change.
- `vm wizard NAME` and `vm registry` create and browse machine plans.

The [reference](#reference) links to a detailed page for each.

### Text console

![The full-screen text console](docs/images/console.png)

Choose **Text console** in the launch menu or type `console`. `desktop` or F7 goes back. It has the colors and the emblem of the desktop, and it tints its lines as the Terminal window does: the folder of a prompt in pale gold, its mark in crimson, a failure in light red and a notice of the kernel in a dimmer gold. Programs color and draw here [as in the Terminal window](#terminal). Shift with Page Up or Page Down shows the lines that scrolled away, and typing returns to the newest one.

- `menu` or F5 opens a menu with numbered shortcuts.
- `display large` doubles the letters, `display contrast` turns on white and bright crimson on black, `display normal` and `display color` undo that. `display save` keeps the choice on a disk. In high contrast only the mark of the prompt and the cursor are crimson. Everything else is white, in the console and in the Terminal window.
- `layout uk`, `dvorak`, `greek` or `korean` changes the keyboard. F1 always returns to US.
- F2, a hexadecimal number and Enter type any character, for example `20AC` for the euro sign.
- `shutdown` writes everything to the disk and turns the machine off.

## Keyboard reference

| Keys | Action |
| --- | --- |
| Super or Ctrl+Esc | Launch menu |
| Alt+Tab, Shift+Alt+Tab | Next, previous window |
| Alt+F4 | Close the window |
| Super+Left, Right, Up, Down | Snap, maximize, restore |
| Super+D | Show the desktop |
| Super+E, N, T, I | Files, Notepad, Terminal, Settings |
| Tab, Shift+Tab | Next, previous control |
| Enter, Space | Use a control |
| Esc | Close a menu or dialog without a change |
| Menu key or right click | Menu of the selected item |
| F1, F3, F4 | US, Greek, Korean keyboard |
| Alt+F2 | Type a Unicode number |
| F5, F6, F7 in the text console | Shortcuts, settings files, desktop |
| Shift+Page Up, Shift+Page Down in Terminal and the text console | Older lines, newer lines |
| Ctrl+C, Ctrl+Z in Terminal and the text console | Stop, pause the program in front |

## Disks, backups and recovery

**Power loss.** You can turn the machine off at any moment. A change is on the disk completely or not at all. That holds for moving a folder, replacing a file and emptying a large trash. If the newest state turns out to be damaged, the system goes back by one change and says so.

**Copy files out.** Shut the machine down first. These commands run on the host and never write to the disk.

~~~powershell
python tools/home.py DISK.vdi list
python tools/home.py DISK.vdi check
python tools/home.py DISK.vdi get "Documents/first note.txt" note.txt
~~~

**Install on an empty virtual disk.** The [installer ISO](BOOT.md#experimental-installer-iso) writes the system to a new 64 GiB disk that you prepare on the host. It shows the target and asks for its number before it writes anything.

**Rescue.** The [recovery ISO](BOOT.md#recovery-iso) reads the settings of an installed disk without changing it. `python tools/rescue.py` [builds a new disk](BOOT.md#offline-file-recovery) from a damaged one and brings `/home` along.

**Verify the system.** `python tools/rescue.py DISK.vdi --verify-system` [compares](BOOT.md#offline-system-verification) boot files and programs with your build.

## How the system works

~~~text
UEFI firmware
  └─ boot loader          memory map, framebuffer, then leaves the firmware
      └─ kernel           own page tables, timer, interrupts, drivers, files
          ├─ shell        its own memory, checked kernel calls
          ├─ desktop      its own memory, 17 checked kernel calls
          └─ programs     up to four at a time, each with its own memory
~~~

- **Boot.** One EFI program loads the kernel, checks the hardware it needs and takes over the screen.
- **Isolation.** The shell, the desktop and every program run in user mode with their own memory. Code is never writable and data never runs. A fault ends only the task that caused it.
- **Foreign programs.** The kernel reads ELF, PE and Mach-O files and answers the calls of their systems. Their page tables hide the kernel's view of memory, and every pointer they pass is checked page by page.
- **Desktop.** One task draws everything into its own buffer: shapes, letters, icons, wallpaper and shadows. The kernel copies finished parts to the screen and checks every request.
- **Files.** `/home` is a tree of 4 KiB blocks. A change writes new blocks and then switches one header, so nothing that is still needed is ever overwritten. Each pointer holds the checksum of its target.
- **Drivers.** SATA, PS/2 keyboard and mouse, serial port, framebuffer, clock and the power switch of VirtualBox.
- **No panics.** All guest code links without any library. A possible panic in it becomes a link error, so it cannot ship.

[The design](design.md) explains each part, its limits and the alternatives.

## Speed

Measured in VirtualBox on a Ryzen 5 5600X with 1 GB for the machine:

| Operation | Live ISO | Disk on NVMe | Disk on a slow USB drive |
| --- | --- | --- | --- |
| Copy a file | 190 to 380 MB/s | 87 MB/s | 9 MB/s |
| Check every checksum | 1,600 MB/s | 170 MB/s | 28 MB/s |
| Save a small file | 2 ms | 3 ms | 5 to 9 ms |

Programs of a Linux distribution on a disk, measured the same way while other programs kept the computer busy:

| Operation | Time |
| --- | --- |
| Start `/bin/true` 100 times in a loop of the shell | 0.12 s |
| Start yq, a program of 15 MB, the first time and again | 0.03 s and 0.01 s |
| Read a file of 15 MB the first time and again | 0.48 s and under 0.01 s |
| Copy 8 MB into another file | 0.01 s |
| Show a file of 4,000 lines in the text console, with nothing attached to the serial port | 0.1 s |

Blocks that were read stay in memory, and what programs write is collected into pieces of up to 1 MiB.

The work does not grow with what is already there:

| Operation | Before | Now |
| --- | --- | --- |
| Create a file in a folder of 1,000 | 0.12 ms | 0.02 ms |
| Create a file in a folder of 16,000 | 3.5 ms, 543 block reads | 0.02 ms, no block read |
| Fill a folder with 16,000 files | 24.5 s | 0.2 s |
| Type a letter in a note of 4 MB | 8 ms | under 2 ms |
| Paint a background | about 60 ms | about 35 ms |

These five were measured with the system's own code on the build computer, without a disk. Finding a free page of memory, a free disk block or a file takes the same number of steps however full things are, and a text search looks at every byte once. [The design](design.md#cost-of-operations) lists the cost of each operation and how the tests check it.

## Build and test

You need Windows with Python 3.13 and Rust 1.100 for `x86_64-pc-windows-gnu`. Nothing else is downloaded. VirtualBox is only needed for the tests that start machines.

~~~powershell
python tools/build.py              # four images and the first disk, about a minute
python tools/test_desktop.py       # every window with real key codes and pointer events
python tools/test_picture.py       # the picture decoder: colors, sizes and damaged files
python tools/test_volume.py        # the filesystem against a model, with replayed power cuts
python tools/test_build.py Terminal  # the terminal: sequences, colors, frames, random bytes
python tools/run_suites.py         # every VirtualBox suite, 20 to 30 minutes
python tools/programs_smoke.py     # programs for Linux, Windows and macOS
python tools/tour.py               # follow PLAYTEST.txt word for word in VirtualBox
python tools/reproduce.py --local  # rebuild in an empty folder and compare every byte
~~~

The tests are part of the design:

- **Twin.** VirtualBox and a copy of the desktop on the host get the same keys and clicks. Their screens must match pixel by pixel.
- **Power cuts.** The filesystem's kernel code runs over a simulated disk that loses, reorders and tears writes at every point. Virtual machines lose power for real at 16 selected moments.
- **Second reader.** `tools/home.py` implements the disk format again, so the two check each other.

`python tools/tour.py --pictures docs/images` also takes the pictures on this page. [The build guide](BOOT.md#reproduce-on-windows) and [the test plan](TESTING.md) have the details.

## Map of the repository

| Path | Contents |
| --- | --- |
| `boot/` | Boot loader, kernel, drivers, filesystem, terminal and shell commands |
| `desktop/` | Desktop, window toolkit, fonts, icons, wallpapers and applications |
| `user/` | The shell's input line and the small programs |
| `seed/` | First files of `/home` |
| `samples/` | One small program that is built for Linux, Windows and macOS |
| `protocol/` | Library for the MS5P message format |
| `tools/` | Build, packaging, recovery, machine manager and all tests |
| `docs/images/` | Pictures of this manual |
| `build/`, `deploy/` | Generated images and playtest folders, not in Git |

## Troubleshooting

- **The machine does not start.** Turn on EFI and I/O APIC, use SATA, VMSVGA and at least 1 GB of memory. The packaged machines are set up this way.
- **The pointer jumps or sticks.** Turn off **Input > Mouse Integration** and click inside. The right Ctrl key releases the pointer.
- **The Windows key opens the host's menu.** Use Ctrl+Esc, or turn on **Input > Keyboard > Auto Capture Keyboard**.
- **Everything is too small.** Open **Settings** and choose a larger interface size.
- **The screen shows text instead of the desktop.** Type `desktop` or press F7. On an installed disk, turn on **Start with the desktop** in Settings.
- **A red notice says the files were repaired.** The last change before a crash or power cut may be missing. Everything else was checked and is intact.
- **"Everything is read-only".** Shut down and make a copy of the disk. Then see [offline recovery](BOOT.md#offline-file-recovery).

## Limits

- One user, no login, permissions, encryption, links, quotas or older versions of files under `/home`.
- One window per application. All windows share one process, so a crash closes them all.
- Foreign programs are for x86-64 and the command line, without networks. [The list](#linux-windows-and-macos-programs) says what is missing.
- The terminal has sixteen colors and gives programs no pointer. It keeps 1024 lines that scrolled away, in the width that they had.
- The shell keeps up to eight commands paused or behind the prompt. A command whose text goes into a file or into a filter of the shell cannot be paused.
- No sound, network, printing, screen reader or animations that can be reduced.
- Text on screen covers ASCII, Latin-1, Greek and modern Hangul.
- Disks hold up to 64 GiB. Paths take up to 512 bytes and 32 levels.
- A very large copy keeps the rest of the system waiting until it is done.
- The checksums find accidental damage, not deliberate changes.
- Only the devices of a VirtualBox machine are supported, and only one host has been tested.

## Reference

**Desktop and files:** [graphical desktop](BOOT.md#graphical-desktop) · [folders and files](BOOT.md#folders-and-files) · [disk format](BOOT.md#home-volume-ms5fs003)

**Installing and recovering:** [live ISO](BOOT.md#live-iso) · [playtest package](BOOT.md#package-a-live-playtest) · [installer](BOOT.md#experimental-installer-iso) · [interrupted installation](BOOT.md#inspect-an-interrupted-installation) · [resume on a clone](BOOT.md#resume-on-an-independent-clone) · [recovery ISO](BOOT.md#recovery-iso) · [offline recovery](BOOT.md#offline-file-recovery) · [selected older files](BOOT.md#recover-selected-older-files) · [damaged snapshot](BOOT.md#repair-a-damaged-snapshot) · [system verification](BOOT.md#offline-system-verification)

**Shell:** [completion](BOOT.md#complete-a-name-with-tab) · [line editing](BOOT.md#edit-a-command-line) · [history](BOOT.md#recall-shell-commands) · [console and keyboards](BOOT.md#keyboard-layouts-and-display-checks) · [executable layout](BOOT.md#user-tasks-and-prototype-abi-1)

**Pipelines on settings files:** [storage](BOOT.md#inspect-guest-storage) · [sort and limit](BOOT.md#sort-and-limit-guest-output) · [fields and totals](BOOT.md#select-fields-and-calculate-totals) · [read selected files](BOOT.md#read-files-selected-by-a-pipeline) · [substitute](BOOT.md#substitute-text-in-a-pipeline) · [match and count](BOOT.md#match-extract-and-count-pipeline-rows) · [save output](BOOT.md#save-pipeline-output) · [extract](BOOT.md#extract-characters-and-fields)

**Editing settings files:** [browser](BOOT.md#browse-settings-files) · [editor](BOOT.md#edit-a-note) · [find and replace](BOOT.md#find-and-replace-text-in-the-shell) · [recover a file](BOOT.md#recover-a-file-in-the-shell) · [recover missing files](BOOT.md#recover-a-missing-file) · [roll back](BOOT.md#roll-back-the-guest-file-table)

**Machine plans in the guest:** [wizard](BOOT.md#create-a-vm-plan-with-the-keyboard) · [registry](BOOT.md#browse-saved-vm-plans) · [budget](BOOT.md#check-a-vm-resource-budget) · [audit](BOOT.md#audit-saved-vm-plans) · [virtualization features](BOOT.md#check-virtualization-features) · [stopped handles](BOOT.md#open-a-stopped-vm-handle) · [private pages](BOOT.md#manage-private-guest-pages) · [load files](BOOT.md#load-a-file-into-stopped-vm-memory) · [protect pages](BOOT.md#protect-stopped-vm-pages) · [copy](BOOT.md#copy-a-stopped-vm-handle) · [compare](BOOT.md#compare-stopped-vm-memory)

**RAM disks in the guest:** [edit](BOOT.md#edit-detached-ram-disks) · [view sectors](BOOT.md#view-a-ram-disk-sector) · [compare](BOOT.md#inspect-changes-between-ram-disks) · [transfer](BOOT.md#transfer-a-virtual-sector) · [move](BOOT.md#move-a-ram-disk-between-stopped-handles) · [save and restore](BOOT.md#save-and-restore-a-ram-disk) · [compact](BOOT.md#compact-a-saved-ram-disk) · [update](BOOT.md#update-a-saved-ram-disk) · [list and remove](BOOT.md#list-and-remove-saved-ram-disks) · [exchange with the host](BOOT.md#exchange-guest-archives-with-standalone-vdis)

**Virtual serial port:** [output](BOOT.md#test-virtual-serial-output) · [initialize](BOOT.md#initialize-virtual-com1) · [loopback](BOOT.md#test-virtual-com1-loopback) · [run from a disk](BOOT.md#run-a-serial-diagnostic-from-a-saved-disk) · [pause and resume](BOOT.md#pause-and-resume-the-serial-diagnostic) · [input](BOOT.md#send-input-to-virtual-com1) · [poll](BOOT.md#poll-virtual-com1) · [exits](BOOT.md#inspect-serial-diagnostic-exits)

**Machine manager on the host:** [profiles](BOOT.md#offline-machine-profiles) · [import a plan](BOOT.md#guest-vm-plans) · [choose an ISO](BOOT.md#select-a-boot-iso-during-import) · [presets](BOOT.md#installation-and-recovery-presets) · [rename](BOOT.md#rename-a-stopped-machine) · [clone](BOOT.md#clone-a-stopped-machine) · [firmware variables](BOOT.md#profile-firmware-variables) · [one-time boot](BOOT.md#one-time-boot-selection) · [check machines together](BOOT.md#check-registered-machines-together) · [compare plans](BOOT.md#compare-selected-plans-on-the-host) · [disk inventory](BOOT.md#managed-disk-inventory-and-removal) · [disk space](BOOT.md#managed-disk-space) · [interrupted changes](BOOT.md#interrupted-profile-changes) · [interrupted writes](BOOT.md#recover-an-interrupted-managed-disk-write) · [staged disks](BOOT.md#copy-an-unregistered-staged-disk)

**Disk editor on the host:** [create, inspect and clone](BOOT.md#offline-disk-editor) · [standalone disks](BOOT.md#standalone-managed-disks) · [compact](BOOT.md#preview-and-compact-a-standalone-vdi) · [grow](BOOT.md#grow-a-disk-while-cloning) · [verify a larger copy](BOOT.md#verify-an-expanded-disk) · [compare](BOOT.md#compare-stopped-virtual-disks) · [write sectors safely](BOOT.md#journaled-sector-writes)

**Messages without the Internet (MS5P):** [prototype](MS5P.md#framing-prototype) · [three-node drill](MS5P.md#three-node-outage-drill) · [inspect a frame](BOOT.md#inspect-an-ms5p-frame) · [plan a message](BOOT.md#plan-an-ms5p-message) · [preview a relay](BOOT.md#preview-an-ms5p-relay) · [offline custody](MS5P.md#offline-custody-simulation) · [delivery status](MS5P.md#delivery-status-snapshot) · [queue a message](MS5P.md#queue-a-complete-local-message) · [quotas](MS5P.md#shared-custody-quotas) · [relay limits](MS5P.md#relay-payload-limit) · [replay after deletion](MS5P.md#replay-after-deletion) · [rate limits](MS5P.md#per-origin-admission-rates) · [bandwidth](MS5P.md#outgoing-bandwidth) · [route preview](MS5P.md#preview-a-simulated-route) · [route selection](MS5P.md#simulated-route-selection) · [resumed transfers](MS5P.md#preview-a-resumed-transfer) · [resume](MS5P.md#resume-a-simulated-contact) · [route budget](MS5P.md#cumulative-route-budget)

**Project documents:** [specification](SPEC.md) · [requirements](requirements.md) · [design](design.md) · [tasks](tasks.md) · [open decisions](REMEDIATIONS.md) · [boot prototype and evidence](BOOT.md) · [test plan](TESTING.md) · [pinned clean rebuild](BOOT.md#pinned-clean-rebuild)
