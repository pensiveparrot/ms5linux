# ms5linux design

Proposed architecture, draft 0.3. See [requirements](requirements.md) for machine profiles and [SPEC.md](SPEC.md) for subsystem contracts.

## System structure

1. **Boot and recovery.** The EFI loader verifies a selected generation and hands the kernel a memory map, framebuffer and boot record. Keep the previous generation bootable. Recovery can select it without starting the desktop.
2. **Kernel.** Architecture-specific code handles privileged CPU operations, interrupts and page tables. Common scheduling, virtual memory, process isolation, permissions, filesystems and device interfaces serve native programs, compatibility processes and VM workers.
3. **User services.** The installer stages a verified offline closure. The store daemon publishes a generation atomically. Keep home directories and VM disks outside the immutable store and outside system rollback. Back up guest disks separately while stopped.
4. **Desktop.** The compositor and shell provide accessible input, windows, launch menu and settings. Bundled applications share first-party graphics, text, storage and media services. Network services expose local connectivity separately from Internet reachability.
5. **Application loading.** Inspect executable headers and route ELF, PE and Mach-O programs to the appropriate runtime. Keep translation in restricted processes. A VM instead boots a complete guest kernel with its own memory and devices.

### Shell image layout

The embedded x86-64 shell and scheduler probe workers have a dedicated link base above the user stack, heap and TLS. The build packs the entry RVA, one to four page-aligned RX code pages and one read-only NX constants page. Bootstrap, worker launch and shell restart use the same entry calculation. The loader derives the page count from the embedded length and checks the entry against the executable range at compile time. Only the constants page for the active image layout and the task stack are eligible syscall buffers.

The separate address range keeps the existing guard pages and the on-disk MS5APP02 application format intact. Each worker owns private frames for all code pages. Partial construction releases acquired frames through the same ownership path as a normal exit.

### Graphical desktop

The desktop is a single ring-3 task in `desktop/`, next to the shell and the four program slots. It owns a private address space with its image, a guarded 256 KiB stack and an arena for pixels. Code pages never become writable and data pages never execute. The task cannot touch the framebuffer, the file table or another task. It asks the kernel through 17 calls numbered 64 to 80, which no other task may use.

The desktop never passes a pointer. Every buffer sits at a fixed place in an exchange block at the start of its arena, so the kernel has no addresses to check. The kernel copies names and text out of that block before validating them. Call 79 runs one operation on the [file tree](#file-tree-and-home-volume), such as listing a folder or saving a file, with a path in the exchange block and contents in the arena. `desktop/abi.rs` defines the block and the calls, and both sides compile that file.

**Scheduling.** The desktop runs between the turns of other tasks, so input stays responsive while programs compute. It sleeps until input, console output or a timer needs it. The waiting shell gives up its turn as well. When every task sleeps the CPU halts, and the time spent there feeds the processor graph. A fault, exit or `probe-desktop` ends only the desktop. The kernel leaves its address space, frees every page, returns the display to the console and asks the shell to show its prompt again.

**Input.** One interrupt path drains the PS/2 controller and sorts bytes by port. The queue holds 256 events and merges plain motion, so a fast mouse cannot push out keys. Under VirtualBox a driver of about 100 lines asks the hypervisor's guest device for absolute positions and hides the host arrow. It requests nothing else from the host. Without that device the desktop uses relative motion with gentle acceleration.

**Console sharing.** The shell and its programs keep writing to their sheet of cells. While the desktop owns the display that sheet is not painted. The Terminal window reads it, with the colors of every cell, and draws it in the desktop's font. A narrower window wraps longer lines instead of cutting them. Keys typed there return through a call that accepts only codes the keyboard decoder can produce. COM1 stays connected to the same shell.

**Drawing.** The desktop repaints damaged rectangles back to front into its own buffer, skips windows fully covered by an opaque one, then has the kernel copy finished rectangles. Shapes use exact edge coverage in fixed point, so the result does not depend on how damage divides a shape. Text comes from first-party stroke outlines rasterized once per size. Greek, Hangul and Latin-1 reuse the console bitmaps traced as strokes. Icons and two backgrounds are procedural drawings. The three characters, the dragon and the moon are pictures of 1672 by 941 pixels in `desktop/art`, each with a copy of 320 pixels for the previews in Settings. A preview takes about 6 ms from the small copy and 37 ms from the whole picture, measured on the build computer. The characters are drawn in the clean cel style of television anime: large structured eyes, hair in clumps with one hard highlight, one flat shadow per area, thin lines. `desktop/picture.rs` decodes baseline JPEG in one pass and scales each row on the way with a tent filter, so it needs a few rows of memory and time linear in the pixels of both sizes. Settings previews and the Welcome window use the same function on other sizes and parts. Color keeps its full resolution in the files, because red lines on black would blur otherwise. `tools/picture.py` writes them and turns their dark noise into one calm color. The emblem is a picture that `tools/emblem.py` reduces to two masks of 256 by 256 points, one for crimson and one for ivory. `desktop/emblem.rs` takes the mean of up to 64 samples per pixel with whole numbers only, so the desktop and the kernel's text console share it, draw it at any size and color it themselves. High contrast uses the same three colors with nothing in between: white text and lines on pure black and a crimson of seven to one, on the desktop and in the console. The console's frame has the surfaces, the line and the emblem of the taskbar. Colors come from one palette in `desktop/ui.rs`: neutral blacks for surfaces, one muted crimson for what is active and ivory for hints. Large areas never glow, and red never carries meaning alone. A test checks that text keeps its contrast. The emblem is a dragon that bites its tail around the crescent moon. The clock shows the phase of tonight's moon, counted in average months from a known new moon. Glass surfaces tint a blurred copy of the wallpaper, which costs one extra layer and no blur per frame.

**Widgets.** One function per window lays out, paints and handles input. The same code runs once to paint and once per event, so a control cannot appear in one place and react in another. Controls are numbered in order. Disabled ones keep their number so the focus stays put.

**Files and documents.** Files, Notepad and the open and save dialogs keep no copy of the tree. They list a folder again when the volume's generation changes, so a change in the shell shows up within a quarter of a second. Notepad keeps its text in one buffer of 4 MiB with a table of line starts and an undo history of 4 MiB. It remembers the checksum of the file it opened and refuses to replace a file that changed since. Every few seconds it saves unsaved text to `/home/.drafts/notepad` and removes the draft once the note is saved or discarded. After a crash the next start offers it. Deletions move items to `/home/.trash`, where a note on each item keeps its old place. Undo in Files moves items back and never deletes for good.

**Cost.** The image is 709 KB. Memory is 16 bytes per pixel, 8 MiB for drawing and 28 MiB for documents. On the tested VirtualBox host at 1280 by 800, a pointer move took 0.7 ms, a keystroke in Notepad 1.7 ms and a full repaint 4.2 ms (medians from a temporary instrumented build).

**Trade-offs.** One process for all windows is small and fast, but a crash closes everything and can lose the last few seconds of typing. A later version should run applications as separate tasks and keep the compositor alone in this one. Overflow checks are off in the guest image and on in the host tests, which run the same sources. A possible panic remains a link error in the kernel and in the desktop.

### File tree and home volume

One tree joins two volumes. `/home` holds the user's folders and files. The top folder holds the 32 settings files of MS5FS002, which keeps its two snapshots, its commands and its size, and `/.previous` shows its last saved state. `boot/vfs.rs` defines the paths, results and operations once. The shell, the desktop and the host tests compile it, so a path means the same everywhere. Paths stay under 512 bytes and 32 levels, which bounds every walk and the kernel stack.

**Copy-on-write instead of a journal.** [SPEC section 2](SPEC.md#2-system-boundaries-and-boot) asks for a journaled native filesystem with checksums. MS5FS003 reaches the same goal without a journal. A change writes new blocks, then new parents up to the root, then one of two headers. Nothing is ever repaired by replay, because nothing that a header points to is overwritten. A journal would write metadata twice and needs replay code that runs only after failures, which is the hardest code to test. The price is that every change rewrites the path to the root, about three to five blocks for a small file, and that the kernel must know which blocks the last two headers use.

**Checksums in pointers.** Each pointer carries the checksum of its target, so a header vouches for the whole tree and a misplaced or stale block cannot pass as the right one. CRC-32 finds accidental damage. A keyed or cryptographic checksum belongs with encryption, which is a later gate.

**No stored free map.** Mounting walks the folders and pointer blocks once and builds the map of used blocks in memory. This costs time that grows with the number of files, about 0.3 ms for the first files and well under a second for thousands, and it cannot disagree with the folders. Three bitmaps track the state under construction, the last one and the one before. Together they take 6 MiB for a 64 GiB partition.

**Limits as features.** 64 blocks stay reserved, so deleting and moving work on a full volume. A failed write stops all later writes until the next start. A volume with damaged folders mounts read-only and shows what is still readable. The kernel never formats a partition, so a disk it does not understand stays as it is.

**In memory.** The live system runs the same code over page frames. A block takes a page only while something uses it. The volume offers a quarter of the RAM and always leaves 64 MiB for programs.

**Trade-offs.** Folders are lists without an index, so finding a name takes time linear in the number of items. One change runs at a time inside a kernel call, and a copy of many megabytes blocks other tasks. Both are fine for one person's documents and must change before servers or parallel builds. There are no owners, permissions, links, quotas, encryption or user-visible snapshots yet.

### Programs of other systems

A file made for Linux, macOS or Windows runs in ring 3 as it is. Nothing is translated or emulated, and no foreign code is part of the system.

- **Start.** `boot/loader.rs` reads ELF64, Mach-O and PE32+ headers, checks every size and places the parts in a new address space. A Linux program that names a helper for shared libraries gets it: the kernel reads that file from `/home/Linux`, places it at `0x7f0000000000` and starts there, and the helper brings the libraries itself with ordinary calls. A text file that begins with `#!` runs with the interpreter it names. A program for another processor is refused with the reason.
- **Memory.** `boot/foreign.rs` keeps a sorted list of up to 2048 areas with rights and supplies a zeroed page when the program first touches it. A page can be writable or executable, never both. Most Linux programs insist on addresses below 1 GiB, where the kernel sees physical memory. Such a program gets page tables of its own, and the kernel changes to its own tables on every call, fault and interrupt. It reaches the memory of the program page by page, so a wrong pointer is an error and not a fault in the kernel. The tables of such a program are loaded as the very last step before it runs again. Until then the kernel works on its own tables, because the program may have a page of its own at any low address, also where the kernel keeps its notes about it. The kernel's image is never replaced. 16 MiB stay reserved for the rest of the system.
- **Calls.** The `syscall` instruction saves all registers in the frame that the scheduler uses anyway. `boot/linux.rs` answers about 130 Linux calls. macOS programs use the same code under other numbers. For Windows the loader turns each imported function into a stub that calls `boot/win32.rs`, which holds 65 functions of kernel32.dll. A call that has to wait names what it waits for: a time, a key, contents of a pipe or room in it, the end of a child, a word that another thread changes, or a change in a list of files. The task steps back to the instruction and sleeps, and the scheduler wakes it when that has happened.
- **Processes and threads.** A copy of a program gets copies of its pages and of its notes, and the same open files. `execve` puts another program into the same task. A parent collects the end of a child with `wait4`. A thread is a task of its own with its own registers and thread data that shares the areas, files and signal handlers of its program. 32 tasks can exist at one time. `boot/desktop.rs` lists them for Task Manager and ends one on request.
- **Signals.** `boot/signal.rs` knows what happens without a handler and calls the handlers that a program has, on its own stack and with the frame that Linux defines, because programs read and change it. Ctrl+C, `kill`, a broken pipe, the end of a child and faults of the program arrive this way. A fault without a handler ends the program as before.
- **Jobs.** A program carries the number of its job and of its session, and one job has the keyboard (`boot/handles.rs`). Four signals halt a program instead of ending it. Halting is one byte in the notes of the program: the scheduler passes over all its threads until the signal to go on clears the byte, so a paused program costs nothing but its memory, and no thread has to be visited to pause or resume. A parent hears of it through `wait4` and a signal, which is all that Bash needs to run its own `jobs`, `fg` and `bg`. The shell of the system uses the same byte: when all programs of the command in front are halted, it marks them with one of eight numbers, remembers who had the keyboard and how the terminal was set, and shows its prompt. Marked programs are skipped when a new command clears the table of tasks, and new programs take their places from the other end of the table than the small programs of the system, so the two never meet. `fg` and `bg` are one pass over the 32 tasks.
- **Files and terminal.** Open files live in one table of 192 entries (`boot/handles.rs`). Copies of a program share an entry, so parent and child move the same position. 16 pipes of 64 KiB carry bytes between programs and between a program and the filters of the shell. Linux programs see `/home/Linux` as `/` and `/home` as itself. Links are small files that name their target. `/proc` and `/dev` are not stored: `boot/facts.rs` writes their text when a program reads it. The terminal has the modes for whole lines and for single keys, so Bash and fzf can edit a line themselves. [Terminal](#terminal) describes what programs can draw. Writes of a program are collected up to 1 MiB, and its changes wait up to a second for more before they become one generation of the volume. `fsync`, `sync` and the end of the program save at once. A generation arrives completely or not at all, as every change does.
- **End.** A fault, an exit, a signal or **End task** returns every page and table. The shell sleeps until its programs are done and says what happened. A program that needed something missing gets it named.
- **Not there yet.** Networks, graphics, and pages shared between a program and its copy until one writes. Windows programs that need the C runtime library or a window do not start.

### Terminal

Programs of other systems expect a terminal. They color their text, draw frames, move the cursor and take the whole screen for a while. ms5linux has one terminal for the text console and the Terminal window, in four parts that each do one thing.

- **The language** (`boot/term.rs`). A parser takes the output one character at a time and turns it into commands: a letter, a movement of the cursor, a part to erase, a color. It knows the sequences that xterm and the Linux console share. Every other sequence is swallowed whole, so no part of one ever shows as text. It keeps sixteen numbers and a few flags. A character costs constant time.
- **The sheet** (`boot/sheet.rs`). 160 by 80 cells with a sign, an ink and a paper each, a cursor, a part that scrolls, and a second sheet of the same size for programs that draw the whole screen. A command touches only the cells that it changes and marks their rows. Nothing here knows a display, so the tests on the build computer run the same code as the kernel, with overflow checks on and with random bytes.
- **The text console** (`boot/console.rs`) paints the sheet. It remembers what every cell shows and paints the cells that differ, once per write of a program. A screen that scrolls costs the cells that changed.
- **The Terminal window** (`desktop/apps/terminal.rs`) gets the signs and the looks of all cells in one call and draws them in the font of the desktop. The copy of the desktop on the build computer includes the sheet too, so its tests draw what the kernel would hand over.

**Colors.** There are sixteen (`desktop/tty.rs`), tuned to the palette of the system: none is louder than its crimson, and black is a dark gray, because black letters on a black screen help nobody. Programs that ask for one of 256 colors, or for a color by its parts, get the nearest of the sixteen. Bold letters take the bright color of their pair and are drawn one point wider. In high contrast every colored cell is black on white and red is the bright crimson.

**Frames.** The signs from U+2500 to U+259F are no letters of a font. Both sides draw them as rectangles from edge to edge of a cell, at every text size, so the lines of neighbors meet and corners close, also where single and double lines come together. Programs that draw lines with letters after choosing the old set of drawing signs get the same signs.

**Keys.** Keys that are no letters travel as events of their own. The shell gets the codes it always knew. A program gets what a terminal sends, such as `ESC [ A` for the up key, or `ESC O A` after it asked for the other form.

**Questions.** A program can ask where the cursor is and what kind of terminal this is. The answer enters the queue of the keyboard as if someone had typed it. Text that the system prints itself gets no answers, so a file shown with `cat` cannot type into the shell.

**Size.** A program reads the columns and rows of the terminal. When the Terminal window changes its size, or the desktop opens or closes, programs get the signal for that and draw again.

**Tidying up.** Before every prompt and every command the shell ends what a program may have left: the second screen, a hidden cursor, colors, a part that scrolls and half a sequence. A program that crashes leaves a terminal that works.

**Rows that scrolled away.** The sheet keeps the last 1024 rows that left the first screen at its top, in a ring of 160 cells each, about 1 MB that starts as zeros. Keeping a row costs one copy of it. The view is a number: how many rows it is moved back. Both painters ask the sheet for the cells that a row of the display shows and never see the ring, so the text console and the Terminal window scroll with the same code. A view that is back grows by one with every row that scrolls away, so the text that someone reads does not move. The second screen has no such rows. In the text console Shift with Page Up or Page Down moves the view. The keyboard only notes the wish, and the one who reads the keys moves the view, because no interrupt handler calls the console. The Terminal window uses the scroll bar of all windows and tells the kernel where the view is.

**The serial line** gets the text of programs without the sequences, as tests read it. A program therefore cannot draw on a terminal that is connected through COM1 alone.

**What programs learn about each other.** `/proc` is text that the kernel makes when a program reads it (`boot/facts.rs`): a folder for every program, one for each of its threads, and a few files about the whole system. Processor time is counted where the scheduler takes the processor from a thread, as cycles since the thread got it, so it costs two additions per switch. `ps`, `top` and htop need nothing else. The command `trace` writes every call of the Linux programs to the serial line and is how a missing piece is found.

**Clocks.** Programs that draw the screen also want to be woken. A program has an alarm clock and up to eight clocks of its own that send a signal once or again and again (`alarm`, `setitimer`, `timer_create`). The scheduler looks at them once a tick, which is every 16 ms. A thread can sleep until one of some signals waits and take it without a handler. The C library builds clocks that call a function on that.

### Cost of operations

n is the size of the thing named in the row. The tests count block reads at 1,000 to 16,000 files and compare every allocation with a plain search.

| Operation | Work | How |
| --- | --- | --- |
| Take or return a page of memory | O(1) | One bit per frame with two levels of summaries |
| Find a free disk block | O(1) | A summary bit per 64 blocks and per 32,768 blocks, at most 24 words to look at |
| Find, create or delete a file in a folder of n | O(1) expected | Hash index and a tree of free space, built when a large folder is first used |
| Save a change | O(depth of the folder + size of the change) | Copy-on-write tree |
| Move or rename | O(1) for files | Entries embed the item |
| List and sort n names | O(n log n) | Heap sort on a table of offsets |
| Search n bytes for a text | O(n) | Knuth, Morris and Pratt |
| Type a letter in a note of n bytes | O(length of the paragraph) for the layout | Line starts after the edit count from the end of the text. The text itself moves in memory, 0.1 ms per MB |
| Choose the next task | O(1) | Six slots |
| Repaint | O(damaged pixels) | Covered windows are skipped |

Copying n bytes, checking a volume and mounting it stay linear, because each has to look at everything once. Mounting reads folders and pointers but no file contents.

### Shell shortcuts

Shell call 23 returns 1 for the live image and 0 for persistent boots. Only live boots print the quick menu automatically. Both shells accept `menu`. A single digit followed by Enter selects a command. History stores the digit and the shell echoes the expansion before dispatching it through the same handlers as typed commands.

The keyboard translates F5 to the same event as serial Ctrl-G. At an empty prompt the shell holds a selection in the five-row, two-column menu. Arrows wrap within a row or column. A digit selects its corresponding entry. Each preview uses the same command mapping as direct numeric input and fits on one large-text line. Enter submits the digit through the ordinary history and dispatch path. Cancel removes the preview without submitting a line. F2 composition retains priority over the picker.

### Local file browser

The shell handles navigation. Shell call 28 takes a zero-based selection and a writable 256-byte editor record. The kernel sorts references to at most 32 occupied file slots by name, displays five entries at a time and returns the file count. The first 16 bytes of the record identify the selection. The shell puts a zero-padded literal query in the remaining bytes. The kernel validates up to 106 printable UTF-8 bytes and keeps the query intact across page changes. An empty query selects all files. Otherwise the same case-sensitive substring check as `find` selects matches in either the name or text. Empty results return zero. Opening the selection through call 24 rechecks the name before editing.

The preview shows up to 68 UTF-8 bytes, ending on a scalar boundary. If the first content match extends beyond this window, the preview starts at the match. Ellipses indicate omitted text. Browsing invalidates pending filesystem confirmations and preserves the snapshot, file order and previous versions.

The reader uses the same filtered order and record as the browser. Calls 29 and 30 select a current file by index and render its full contents or look up the same name in the previous snapshot. The previous view is read-only. Navigating between views neither commits a snapshot nor updates the search.

The browser keeps the selected name in the editor record and collects a destination using the line editor with a 16-byte limit. C uses `cp` for current files and `restore` in the previous reader. R uses `mv` for current files only. The shell submits these operations directly through call 2. The filesystem checks the names and available slots before committing. Destination input never enters command history.

The list and current reader allow D to request deletion. The shell uses the selected name in the browser record to display the target and build a bounded `rm NAME` command. Only a Y or y input event submits it. Cancellation redraws the same view without modifying the record or the filesystem. Deletion follows the normal snapshot commit path.

The `deleted` view uses call 31 to enumerate previous snapshot entries whose names are absent from the current snapshot. The shell stages a selected entry in its private editor record and saves through create-only call 27. Browsing and canceling leave both snapshots intact. A successful restore advances the snapshot just like any other save.

Bulk recovery previews every previous name absent from the current table. The next filesystem command must be `recover confirm` to authorize a save. Before either preview approval or publication, the kernel maps current records to their matching previous slots or reserves distinct empty slots for new names. A capacity failure leaves both snapshots unchanged. Confirmation copies current records over this plan in the older buffer, swaps buffers and publishes once. Missing records keep their original slots. Current contents win on name collisions.

### Single-line file editor

Shell calls 24 and 25 open and save an existing file. Calls 26 and 27 start and save a new file. Both paths use a 256-byte record entirely within the private stack page. Creation checks for a free slot and an unused name at both steps. It commits only on save. The first 16 bytes hold the zero-padded name. The remaining 240 bytes hold UTF-8 text. Open returns its byte count. Save takes the new count, validates the text and uses the ordinary snapshot commit only for changed contents. Both operations invalidate pending filesystem previews.

The shell reuses its line editor. Only the `edit NAME` or `new NAME` command enters history. File contents bypass command dispatch, completion, menu selection and history recall.

### Shell completion

Tab asks the kernel for the next byte shared by all matching names. The mounted program catalog, validated VM plans and selected file table supply the candidates. The kernel scans these bounded lists on demand and never writes into user memory. The shell reuses its character input and echo path until no extension remains. This costs one call per byte but avoids a second list of names in the shell.

### Command line editing

The input queue keeps partial COM1 key sequences between reads and maps supported keys to control codes before merging PS/2 input. Event 258 marks a rejected sequence. The shell tracks the cursor separately from the byte length. It walks backwards with operation 21 to find group boundaries in either direction. After a middle edit it redraws the bounded line and places the cursor after any group formed across the edit. History stores the submitted bytes only.

### Shell command recall

Keyboard preferences occupy a separate `layout.cfg` record in the same snapshot. Its complete contents must match `MS5LAYOUT1`, a single space and one supported lowercase layout name. Only the layout is persisted. Modifier state and partial input remain transient. Disk startup applies the map before enabling input interrupts. A failed layout load leaves the display preference independent and the current keyboard map unchanged.

The PS/2 driver tags physical Korean letter keys so literal COM1 text and F2 input bypass composition. The shell holds one active scalar in the current line. A key replaces it with up to two three-byte scalars, moving the last consonant to the next syllable before a vowel when needed. Capacity is checked before editing. A layout switch, navigation or literal text ends composition. The queue stays at 512 entries and the shell keeps its 112-byte line limit.

The local console keeps independent text scale and palette settings in the framebuffer driver. Scaling uses 12 by 20 or 24 by 40 pixel cells with the same 160 by 80 storage limit. Resizing resets the cursor and clears the grid because the console has no scrollback for reflow. Palette changes repaint the existing cell buffer without reading device memory. Both operations leave the firmware mode and the serial connection alone.

MS5FS002 publication reuses the AHCI DMA buffer to compare each flushed data sector with the in-memory snapshot. The driver issues the header write only after all 16 comparisons pass. A second flush and header comparison precede success. This adds 17 sector reads per mutation and no additional snapshot allocation. Any read failure or mismatch stops the guest, leaving the current slot available for remount. The diagnostic build alone can inject on-disk mismatches between flush and readback.

MS5FS002 tracks a damaged slot separately from available history. Two identical valid copies provide redundancy with no older generation. On a single-copy mount, `repair confirm` requires a pending repair preview. It rechecks both slots against the mount buffers, halts on mismatch or read failure, then uses the normal verified save path to duplicate the survivor. The active slot and generation stay unchanged. A normal edit also clears the degraded state.

The recovery ISO builds its menu from the validated MS5FS002 buffers before firmware handoff. Show generation numbers, file counts and total text bytes first. On request, page through names and byte lengths in slot order using the same buffers. Only a numeric selection promotes a snapshot to the RAM root.

File rollback uses the two mounted MS5FS002 buffers. The preview compares the current file table to the older table in the direction of the proposed restore. File and volume previews share one pending choice and cannot authorize each other. A confirmed rollback exchanges the buffer references, assigns the displaced generation plus one and publishes to the inactive disk slot using the ordinary flush sequence. The displaced slot remains intact for recovery or undo. This is independent of package generations.

The shell saves preferences explicitly through the ordinary MS5FS002 snapshot commit. The only accepted records are `MS5DISPLAY1` followed by one size (`normal` or `large`) and one palette (`color` or `contrast`) with single ASCII spaces. The disk boot path reads `display.cfg` from the selected snapshot before entering user mode. Validation covers both fields before either changes. Live and recovery boots skip automatic loading.

The console assembles modern Hangul from conjoining jamo during display. It stores the resulting syllable ID in the existing cell. The line editor uses the same group boundaries for navigation and deletion. The renderer draws up to 160 pixels from a temporary 16-row bitmap, using a fixed set of components instead of storing a bitmap for every syllable. Persistent file bytes stay unchanged.

A command line holds 240 bytes. The shell keeps up to seven submitted commands one after another in 720 bytes on its private user stack, which is a single page, so long commands leave room for fewer others. A draft of 240 bytes survives navigation. Lengths bound each copy shown on screen. PS/2 extended Up and Down produce the same events as serial Ctrl-P and Ctrl-N outside Unicode composition. The shell erases the current input using the same text group boundaries as Backspace, then redraws the selected line. Only Enter dispatches a command. The shell links the freestanding memory routines in boot/memory.rs for buffer copies.

### Guest storage accounting

The shell computes usage from the mounted MS5FS002 file table. Each occupied slot contributes its UTF-8 payload length to the used total and its remaining bytes to append capacity. Only unused slots contribute to new-file capacity. The three counts sum to 7,680 bytes. Computing them on demand avoids persistent counters and additional disk reads. File history lookups use the exact filename, since a slot can be reused after deletion.

### Shell pipelines

The filters live in `boot/lines.rs` and work on borrowed rows. For files under `/home` the shell reads the sources into its own pages, up to 4 MiB in total, and passes a table of any number of rows. The bounds in this section are those of the settings files at `/`, where the filesystem dispatcher selects one mounted snapshot and borrows up to 32 rows for the duration of a command. The 512-byte reference array keeps text and slot order intact. A source contributes names of at most 16 bytes or one row per requested file of at most 240 bytes. The parser accepts filters only on listing and file sources. It emits output after all file lookups and filters succeed.

Parsing costs O(B) for B command bytes, bounded by 112. For N requested records, lookup scans at most 32 slots per name. Sorting merges neighboring runs of doubling width, which takes O(N log N) comparisons and keeps the order of equal rows. Each comparison reads up to L bytes per row for long shared prefixes. Deduplication adds O(NL) work. Head and tail adjust slice bounds in constant time after parsing. Each stage reuses the same O(N) storage, and output costs time proportional to bytes printed.

Literal grep compacts matching references in place, preserving order. For an M-byte pattern and N rows of up to L bytes, substring matching takes O(NLM) time in the worst case and O(NL) when comparisons fail after a bounded prefix. Whole-row comparisons take O(NL). Cut parses the range once even on empty input, then narrows each borrowed slice in O(NL) time. Both stages use constant additional space.

A final wc stage returns one decimal row. With 32 rows, 240 payload bytes each and one logical LF per row, the largest count is 7,712. Four bytes suffice for the result. Line counting takes constant time, byte counting takes O(N), and word or Unicode scalar counting takes O(NL). A blank selection remains a row for counting but cannot be saved by itself under MS5FS002.

The awk stage parses a fixed list of selectors once, including on an empty stream. For N rows of at most L bytes and K selectors, field projection takes O(NKL) time in the worst case because each selector scans its row independently. Short leading fields can terminate a scan early. The sum form uses a single selector and takes O(NL) time. Decimal conversion and addition check the unsigned 64-bit limit. A sum emits one row even on empty input. The 112-byte command limit bounds the selector array. A 240-byte buffer holds one projected row, and changed rows and totals use the shared pipeline workspace. No program text is executed outside these two operations.

Numeric sort compares normalized decimal slices by sign, whole digit count, whole digits and fractional digits. It needs no floating point or integer conversion. The stable merge sort retains the first spelling of equal keys with `-nu`. The adjacent-run filter compares complete rows byte for byte and uses the shared scratch area only for count prefixes and their rows.

The xargs stage splits input rows on ASCII spaces and resolves up to 32 names against the source snapshot. A second array of 32 references holds the expanded rows so one list can expand without overwriting unread names. Cat and sort borrow payloads directly. Du uses at most 20 workspace bytes per name for the size, separator and filename. The command never passes input to shell dispatch.

For B input bytes and A arguments, splitting takes O(B) time. Each lookup checks at most 32 names of up to 16 bytes and scans at most 240 bytes to locate the end of a payload. With these fixed limits, expansion takes O(B + A) time and O(A) additional storage. Sorting adds the comparison costs above. An empty list produces no output rows. Validation and lookup failures stop the pipeline before output or commit.

The sed filter shares literal substitution with preview and replace. For N rows of up to L bytes and a nonempty pattern of M bytes, matching takes O(NL) time for bounded prefix comparisons and O(NLM) in the worst case. Copying output takes time linear in its byte count. A 240-byte temporary buffer holds one result. The mounted root owns a separate 7,680-byte workspace outside both snapshots and the kernel stack. Each changed row consumes exactly its result length from that workspace. Unchanged rows keep their references. Earlier results stay allocated until the command finishes, even when a later stage drops or replaces them. The next command starts with the entire workspace available.

The final paste stage and file redirection share one 240-byte buffer. The renderer copies any append prefix from the current destination, then copies selected rows and separators. Rendering takes O(K) time for K bytes up to the first overflow and constant extra space. It finishes before the snapshot commit can overwrite any input. An unchanged record skips the commit. Each changed record uses the same two-snapshot publication path as a normal write. Only the current table receives output, even for a previous-snapshot source.

### Local text editing

The `cut` command reads the current record without allocating a new buffer or committing a snapshot. It checks decimal bounds before scanning the validated UTF-8 payload once. Character positions advance on leading bytes. Field positions advance on ASCII separators. Both modes return a contiguous slice of the original text, including separators between selected fields.

The guest shell searches the current file table directly. With at most 32 names and 240 bytes of text per file, a scan avoids a persistent index and its recovery rules. Preview and replacement use the same bounded substitution routine. It scans validated UTF-8 for an exact byte sequence, copies untouched bytes verbatim and builds the result in the command's existing 240-byte buffer. Only a complete, changed replacement reaches the snapshot commit path.

### Experimental file history

The persistent shell selects the newest valid MS5FS002 snapshot and exposes the other file table only when both generations validate and differ. Before each accepted edit, copy the current 32 records into the spare mount buffer. This costs 8 KiB of memory copying per edit and preserves the existing 17-sector write and two-flush protocol. Listing or reading history requires no disk I/O. Restore copies one record into a free slot through the normal commit path. A failed write halts the guest and the next mount validates both disk copies again.

The shell compares file records by name across the two tables, so moving a record between slots does not count as a modification. A revert preview records the current slot only until the next filesystem command. Confirmation requires the same slot and copies the previous text into a temporary buffer before commit rotates the tables. This keeps the displaced version available without requiring a free slot.

Live and recovery shells start with history disabled, even if the recovery loader used both mount buffers. The first RAM edit replaces every spare file record with the selected session contents. This prevents an unselected disk snapshot from appearing in shell history.

### Experimental installer confirmation

The EFI installer uses one bit per embedded plan record to remember which nonzero sectors are still empty. It checks expected zero sectors too, but excludes them and the separately validated sector-zero marker from the displayed counts. After confirmation, rediscovery must identify the same prepared target and a second read-only pass must reproduce the entire bitmap. The write pass groups up to 64 records with consecutive sectors, checks the reviewed state of the whole group, then writes and rereads each missing stretch. A firmware call can wait for a full timer tick, so single-sector transfers took minutes. This bounds review memory by plan length and preserves the payload, backup GPT, primary GPT and protective MBR flush order. Firmware does not provide an exclusive disk lock here. Concurrent changes during writing can still interrupt installation.

## MS5P local fragmentation

The freestanding Rust sender borrows payload slices. The Python reference builds a bounded tuple of DATA frames using the same payload limit and zero-based indexing. Validate the object and encode all fragments before taking the store lock. The host simulator admits one message, inserts its frames and publishes the queued state in one transaction. A failed insert rolls back the whole submission. An exact retry compares the original encoded frames in index order and preserves scheduling state. Incoming fragments continue to commit individually for resumable reception.

Keep [message quotas](MS5P.md#shared-custody-quotas) on the owner row. Read both limits inside the transaction that reclaims expired messages and admits a new ID. Preserve one slot for the local node when it has no retained messages. Policy changes share the writer lock with admission. Completing a partial assembly and replaying a matching fragment use the existing slot. Report quota usage from the same snapshot as delivery state.

After consent checks, capture peer message occupancy and fragment inventory in one transaction. Count retained messages across all destinations, excluding records that would expire at the peer's current tick. Use the same local reservation rule as admission. Keep full origin identifiers and matching retained keys inside the selector. A new ID needs both a remote slot and origin capacity. Existing transfers can continue even after quotas shrink. Release the peer snapshot before reserving a sender attempt and recheck admission at the receiver.

Use the peer clock to separate expired records from active messages and ignore retired IDs whose retention window has ended. Match replay history by origin and message ID across destinations. Retain destination, fragment count and priority for active records so the selector can check both complete and partial messages before reserving a transmission. Keep this metadata inside the simulator. A blocked ID leaves sender state unchanged and does not imply receipt.

Capture per-origin refill delays at the same peer tick as quota usage and partial fragments. Ignore fully refilled rows. If the origin table is full, an untracked sender waits until the earliest row refills completely. Tracked senders use their own remaining credit. Apply these checks to otherwise eligible missing fragments and new messages. Report the minimum delay only when no eligible transfer can proceed. Keep the receiver's admission transaction authoritative.

Store one [relay payload ceiling](MS5P.md#relay-payload-limit) per simulated node. Read the next hop's ceiling with its partial inventory after checking consent. Use the largest payload across the sender's complete message when selecting a path. A relay repeats the check against the incoming fragment and the largest stored part in its own admission transaction. Preserve prior custody on policy changes and recheck the ceiling before forwarding. The ceiling is independent of the outgoing bandwidth bucket, which counts encoded bytes.

## MS5P delivery reporting

The [outage drill](MS5P.md#three-node-outage-drill) drives the host scheduler and custody stores with a shared simulated monotonic clock. Each trial has separate databases. Close the receiving store before handing length-prefixed DATA to an isolated child over its input pipe. Immediately after the final admission in each batch, the child exits without SQLite cleanup. The exit code distinguishes incomplete reception from a completed commit. Recover notices from the reopened database and verify the missing index or inbox contents before advancing the sender. Keep origin, destination and notice events in the harness. Only a successful exchange advances the recorded contact time for its link. Equal fragment sizes and a one-second retry interval keep totals stable across retry jitter. The evidence packager regenerates and hashes the simulation report alongside boot results.

The [host custody simulation](MS5P.md#delivery-status-snapshot) commits one latest confirmation per message in the transaction that updates relay or delivery state. Its composite foreign key follows the origin and message ID and cascades on deletion. Changing epochs clears notice timestamps so a report never subtracts ticks from different clocks. The simulator refreshes expiry before reporting. The separate read-only inspector uses one SQLite snapshot at the saved tick and counts fragments without loading their payloads.

The [route preview](MS5P.md#preview-a-simulated-route) checks clock continuity inside a deferred read transaction. It shares the dispatcher's policy ranking and due-fragment selection. The scheduler excludes expired messages by deadline without rewriting rows. An optional [simulated contact](MS5P.md#preview-a-resumed-transfer) restricts routes to the chosen next hop. Check local policy before reading the peer's unexpired partial index sets. Release each snapshot before opening the next, then recompute eligibility and select the earliest due missing fragment in a fresh sender snapshot. Each node uses its own clock. Only dispatch reserves a fragment, rotates priorities and charges the route budget.

## Local live playtest

The host packager checks the live EFI and ISO hashes and regenerates the expected optical image before publishing a directory under `deploy/`. Beside the live machine it writes an installed one from the same layout code as the installer, so a playtest can check that files survive a restart. The ISO digest identifies the build. Each new package receives independent VirtualBox machine, DVD and disk UUIDs with relative paths. Publish the staged files together and preserve existing directories because VirtualBox can write user settings there. The packaging command does not register or start a VM.

## Virtual Machine Manager

### Offline VM resource comparison

A diskless plan uses the exact mode and size pair `live 0` in MS5VM001. The guest stores no media path. Import requires a host-selected read-only ISO and binds its identity to confirmation. Creation skips VDI publication. A later explicit configuration can attach a disk.

Shell operation 33 takes a selection index and an action (preview, show or open). Each call rebuilds the list of valid plan slots from the current 32 file records. The registry stores no duplicate settings. Browsing and showing leave handles untouched. Opening uses the same stopped handle allocator as `vm open NAME`.

Registry actions 32 through 63 preview matching disk archives. Actions 64 through 95 open a copy. Bit 7 selects the previous snapshot for both operations. The low five bits select a matching archive in the chosen snapshot's file order. The previous preview compares the selected archive against its current namesake by logical sector. This comparison temporarily holds two decoded disks and never allocates a handle. Each scan validates one disk at a time and drops its temporary frames before continuing. Invalid or mismatched disks are skipped. Allocation failure stops the scan so later entries cannot shift into the selected position. Enter repeats selection and calls the existing archive opener.

The shell passes the name in bytes 0 through 15 and three cyclic offsets for CPU, RAM and disk size in bytes 16 through 18. Selecting a preset clears the offsets. The kernel maps them into bounded choices, ignores disk overrides for live and install modes and computes the VDI range from the same plan shown by `vm show`. The shell passes the preset selection to operation 32 using the same bounded stack record as the editor. The kernel checks the name, file capacity and case-insensitive plan conflicts on each preview and again on save. Only Enter requests a commit. Presets share the `vm create` parser and record writer.

The guest planner decodes each saved plan once per aggregate query. The same accumulator supplies VDI estimates for individual plans, `vm space`, `vm budget` and `vm fit`. For new or changed settings, `vm plan` counts the proposed record once and skips the exact saved name. Other valid plans count even when their names collide on host import. Previewing leaves both snapshots and open handles unchanged. For a nonempty group, both the preview and `vm fit` add 1,024 MiB once and 128 MiB per VM. The host reports this total against the same available memory sample used for its guest budget, before subtracting reserves or clamping to zero. Each plan adds its requested CPU and RAM plus the initial and maximum file lengths for a new VDI. The limits are independent and supplied by the user. No values are persisted or reserved.

For N slots and at most L bytes per record, aggregate decoding takes O(NL) time and constant auxiliary space. For K selected names the guest scans up to N filenames of at most 16 bytes per name and decodes K records in O(K(N + L)) time. A 32-entry slot map rejects duplicates before reporting totals. With 32 slots the upper bounds are 8,192 vCPUs, 33,554,432 MiB RAM and 8,388,672 MiB of VDI files including headers and maps. All totals fit in unsigned 32-bit counters. The comparison subtracts the smaller value from the larger so a shortfall cannot wrap around.

The host filters the selected snapshot by exact filename before checking media and name conflicts. Duplicate, absent or invalid selections fail the whole query. Individual configuration checks use total memory. The group budget samples available memory separately and deducts one host reserve plus a framebuffer for each VM. CPU demand assumes one logical CPU per requested vCPU. The two disk comparisons use the same free-space sample. The manager reports requirements even for blocked plans. It creates no VM, disk or reservation during this comparison.

### Create and run

The launch menu opens a per-user machine list with state, allocated resources and last error. New Machine walks through name and media, CPU and memory, disk selection and a final review. Offer the M2 profile as a preset. Show virtual capacity separately from current host usage. A disk-only action opens the same disk editor without creating a VM.

The desktop submits a versioned configuration to a per-user service. Store a stable machine ID, display name, CPU count, RAM, firmware profile, boot order, disk IDs, media references and device settings. Store firmware variables per machine. Stage new files in a private directory, flush them and publish the configuration last. On cancellation remove only unpublished files created by this operation.

### Storage

Use one independently written VDI codec for release tooling and the manager. Start with standalone fixed and dynamic images. Validate header version, geometry, offsets, block map, file bounds and arithmetic before use. Reject parent-dependent images. Test interoperability with a disposable copy on the external VirtualBox test host.

Open regular files through owner-authorized handles. Lock by file identity across aliases. Reserve space for fixed images before publication. For dynamic images, return zeros for unallocated blocks. Persist new block data before publishing its mapping. Journal mapping changes and honor guest flushes. On recovery replay complete changes or retain the prior mapping. If integrity is uncertain, refuse writes and offer read-only inspection. Guest filesystem recovery remains a separate step.

Clone a stopped image into a temporary file with a fresh disk ID. Verify logical contents before publication. Keep the source intact on failure. Track disk references separately from VM registration and recheck them under lock before deletion.

### Guest plan audit

The guest checks the active snapshot for the same record prefix as host discovery. It decodes each candidate once and retains up to 32 borrowed ASCII filenames. Malformed records are reported separately. A second pass groups valid names in file slot order with ASCII case-insensitive comparisons. Removing each name from the temporary list after its first match keeps a three-way conflict in one group. No file contents or handle state change. Host discovery remains responsible for registry and resource checks.

### Machine identity and display names

The registry keys a stopped machine and its firmware variables by machine UUID. A display name can change in the same registry commit as other settings. Creation, cloning, import and rename share name validation under the registry lock. A new name cannot shadow a registered machine UUID or match another name after case folding. Disk references follow the machine's current name in inventory reports. The manager never renames a media file or rewrites a guest plan when changing a display name.

### Stopped profile cloning

The host manager validates the source under the registry lock and holds its disk lock through publication. It copies persistent resource and boot settings into a fresh profile, rechecks the ISO digest and shares only the read-only ISO. Firmware variables and one-time overrides remain with the source. The VDI follows the managed disk publication procedure. A final registry commit attaches the independent disk and registers its machine together. A crash between publication and registration leaves a recoverable detached disk.

### Standalone clone sizing

Standalone inspection and managed disk space queries use the same locked allocation report. Count free and explicit zero slots from the validated map. Only a requested scan reads mapped blocks to estimate compact file length and savings. A pending journal prevents scanning until replay.

The offline editor and managed disk builder share the logical nonzero block scan for compact dynamic copies. A review holds the source lock and counts one MiB per selected block plus two MiB of metadata. Fixed copies use the virtual block count. Default dynamic copies use the existing mapped block count. Execution repeats selection and checks free space on the destination volume before staging. Neither path rewrites the original image.

Standalone, detached managed and stopped profile clones accept an optional destination capacity in MiB. Under the source lock, reject smaller disks, capacities above the map limit and expansion of prepared installer targets. Preserve the logical prefix byte for byte. Leave the extension unmapped for dynamic disks and materialize zero blocks for fixed disks. Publication verifies mapped blocks before exposing the new disk. Partition metadata and filesystem geometry are outside this operation.

### Offline disk comparison

Both front ends use the same logical VDI reader. The manager checks the registered file identities under the registry lock. The comparison holds both image locks, requires equal capacities by default and walks corresponding logical blocks. Pairs of unallocated or explicit zero slots require no data reads. Equal blocks skip sector scanning. Adjacent changed sectors form one range even across block boundaries. The scan counts every difference and retains only the first 16 ranges. Apart from the validated maps, memory use stays bounded independently of disk size and fragmentation.

Growth verification requires a strictly larger second image. Treat the first disk as logically extended with zeros for the comparison only. Count changed original sectors and nonzero added sectors separately while preserving contiguous ranges across the boundary. Skip unmapped and explicit zero blocks in the extension. Report successful growth only for distinct disk UUIDs and zero differences. Keep equality false because the capacities differ.

### Registered machine group checks

The host manager resolves names and IDs under the registry lock, rejects duplicate IDs and verifies each selected profile on a copy. One exit stack holds every VDI lock through the final resource sample. The report derives effective boot order without consuming the saved override. ISO digests are checked at inspection time. The manager samples free space once per filesystem device identified by the open disk handle. Each disk contributes its maximum VDI length minus its verified current length to that device only.

For K selections and N registered machines, selection scans O(KN) entries with bounded profile names. Media checks scan the selected VDI maps and hash each attached ISO in time linear in the bytes inspected. Grouping uses expected O(K) dictionary work and O(K) additional records. The check holds at most K disk handles and parses one block map at a time. All handles are released on success or failure.

### Execution boundary

The current `vm caps` command reads CPUID on the executing CPU. It checks the maximum basic and extended leaves before querying VMX and SVM. It queries NPT only if SVM is advertised and leaf 0x8000000A exists. It never accesses model-specific registers, enables virtualization or opens media. Results describe exposed features and cannot authorize launch.

The stopped VM prototype keeps four slots in the shell's kernel state. Only the shell can dispatch these commands. A successful open publishes a fresh nonzero ID after both frames are allocated. Reusing a slot preserves the increasing ID sequence, including across shell restarts. Exhaustion fails closed. The kernel resolves a guest physical byte only within its two fixed endpoint pages or up to 16 explicitly assigned interior pages. Each handle has a bounded array of guest page numbers and owned frames. The shell's table occupies static kernel storage. Range operations check the exclusive end for overflow and exclude the fixed pages. Mapping checks overlap and capacity, then acquires the full set of zeroed frames before publishing any entry. Unmapping checks complete coverage before dropping frames. Lookup and validation scan at most 16 entries regardless of the requested RAM size. The supervisor identity map provides access while the handle owns those frames. No user mapping, hardware translation table, disk attachment or vCPU is created.

Each stopped disk-backed handle has a sparse RAM disk with 2,048 addressable sectors per planned MiB. The 64 optional logical sector numbers are grouped into eight sets of eight. Each set owns a private 4 KiB frame allocated on its first nonzero write. Gather a complete sector from mapped memory before modifying the disk. On reads, reuse the memory loader's permission and range checks before changing memory. Zero writes remove entries and release each frame when its group becomes empty. The disk has no mappings into guest RAM. Memory comparison and page counts exclude it.

Opening a stopped handle with an archive reads the current plan and selects one filesystem generation for all archive parts. The decoder builds a private sparse disk. Check exact capacity before allocating the two boundary pages. Publish the handle only after all allocations succeed. Failure drops the staged frames and leaves both ID counters unchanged. Direct opening uses no detached slot and creates no persistent binding.

A detached RAM disk moves into one of four shell-owned slots. The handle retains its planned sector count and an empty drive. Copying that handle preserves the empty drive. Attachment checks the stopped state, drive vacancy and exact capacity before moving ownership. Neither operation allocates or copies frames. A populated slot owns up to eight frames, so detached storage uses at most 128 KiB of payload memory. Each successful detach gets a fresh disk ID independent of handle IDs. Attachment and confirmed discard retire that ID. Shell reset releases all disks and keeps the ID counters until reboot.

The read-only disk comparison viewer shares the sparse comparison code with `vm media compare`. It orders the union of differing sector addresses in a fixed array of at most 128 entries. Each redraw reads the selected sector from both disks, treating extended space on the smaller disk as zeros. Only differing byte offsets appear. Operation 34 uses bytes 112 and 113 for the sector index and change page in this mode.

The read-only sector viewer uses shell operation 34. The shell supplies the command in the first 112 bytes of a checked stack record. A little-endian sector number and one page byte follow. The kernel resolves the disk and checks bounds on every request. It reads one sector into a temporary buffer and displays 64 bytes, replacing nonprintable ASCII with dots. N and P scan at most 64 occupied sector slots with a reusable 512-byte buffer. They compare each nonzero page by logical sector and page number, preferring candidates in the requested direction before wrapping. The scan cost is independent of virtual capacity. Viewing an attached disk requires a stopped handle and leaves guest memory untouched.

The standalone RAM disk editor uses the same four slots and disk IDs. Creation, cloning and detachment check slot and ID availability before publishing. Failed allocations leave the source and ID counter unchanged. A blank clone has no frame. A populated clone owns a separate copy of the allocated frames and sector map. Inspection reports capacity, payload allocation and occupied sector numbers without printing contents. Comparison checks the union of the two sparse maps, at most 128 sector numbers, independently of virtual capacity and allocation order.

A detached clone can retain or increase capacity through 262144 MiB. Check the requested size before copying frames. Publish the new ID only after copying every occupied frame. Growth allocates no frames for the extension. Extended comparison requires a larger destination and counts differences across the union of occupied sector numbers, treating the source extension as zero. Ordinary comparison, attachment and archive replacement still require matching capacities.

Direct sector edits stage one 512-byte sector on the stack. A patch uses the entire current file at a checked byte offset. Verification and preview count differences without allocating disk frames. Preview binds the disk ID, sector, offset and filename to the next filesystem command. An empty filename identifies a whole-sector clear. Confirmation repeats the checks and writes through the sparse disk allocator. Archive updates remain separate.

Detached disk archives use the shell's existing workspace and a single MS5FS002 snapshot commit. The stream starts with ASCII `MS5RAM01` followed by 12 Base64 characters encoding a little-endian 32-bit capacity in sectors, an 8-bit record count and a little-endian CRC32. Each record is 688 Base64 characters encoding a little-endian 32-bit LBA and 512 bytes. The CRC covers the five raw capacity and count bytes followed by the encoded records in slot order. All Base64 groups are unpadded. Split the stream into 240-byte files, starting with the base name and appending .01 through .31 as needed. The 7,680-byte file table fits 11 records plus the header. The last file contains only the remaining characters.

Use `MS5RAM02` for more than 11 records, explicit compact saves and updates to compact archives. The 16 Base64 characters after the magic encode little-endian capacity in sectors (u32), count (u8, maximum 64), encoded body length (u16), a zero byte and CRC32 (u32). Compute the CRC over the first eight decoded header bytes followed by the encoded body. Each Base64 record contains a little-endian u32 LBA and u16 mask. Bit i selects bytes 32i through 32i+31 of the sector. Store only groups containing nonzero bytes in increasing bit order. Append zero bytes to reach a multiple of three before encoding. Reject empty masks, redundant zero groups, nonzero padding and trailing data. The same 32-file limit applies to both formats.

Save checks every destination name and the total slot requirement before preserving the previous snapshot. Restore checks exact part lengths, capacity, count, checksum, encoding and distinct in-range LBAs with nonzero data. A temporary disk owns any allocated frame until successful publication. Errors leave the detached table and ID counter unchanged. Restore never edits the archive.

Save preview uses the save encoder, filename checks and slot checks without publishing or reserving space. Compaction reads a complete current archive into a temporary disk and encodes it in compact format in the same workspace. Only a strict reduction in file slots permits a write. Bind confirmation to the operation and base name, repeat validation, and reuse the original slots in one snapshot commit. Keep the old archive in the previous generation. Neither preview nor compaction allocates a detached ID.

Preview, save and update accept either a detached disk ID or a stopped handle with an attached disk. The archive encoder borrows the disk in place. It consumes no detached slot and leaves the drive attached. A paused diagnostic blocks access.

Archive replacement requires an intact current archive and a disk of equal capacity. Preview compares logical sectors, counts reusable parts and checks any additional names and slots. The next filesystem command can confirm only the same source type, ID and archive name. Confirmation repeats validation before preserving the current snapshot. The replacement clears exactly the old part names and publishes all new parts in one generation. Equal disks produce no write. Previous-version restore reads every part from the preceding filesystem snapshot without mixing generations.

Archive inventory scans a single snapshot for MS5RAM01 and MS5RAM02 headers and validates each candidate with the restore decoder. It releases the temporary frame after each candidate and consumes no disk ID or detached slot. A removal preview lists the exact names implied by a valid header and binds confirmation to the base name. The next filesystem command must confirm that removal. Revalidate the complete archive, preserve the previous snapshot and publish a replacement with zero parts. Never remove files by prefix or change live disk ownership.

The host archive converter reads a selected valid guest generation under the VDI lock. Export validates either archive format and groups sectors by logical MiB block. It stages and verifies the requested standalone layout using the VDI editor. Import scans mapped blocks in logical order, rejects more than 64 nonzero sectors or an encoded stream over 7,680 bytes and checks every archive filename and the guest file count. It rebuilds a fresh guest from local system files and the selected text snapshot, starting at generation zero. Both directions require a new output path. The converter keeps at most 11 payload sectors on import and 11 materialized data blocks on export, independently of virtual capacity.

A stopped handle can be copied into a vacant slot. The kernel stages independent frames for the two boundary pages and each mapped interior page, preserving page numbers and software permissions. It reads the captured settings directly from the source handle. No saved plan lookup, storage access or diagnostic session transfer occurs. The serialized shell call publishes the copy and advances the ID counter only after every allocation succeeds. A partial copy drops its frame owners on failure. The copy takes at most 26 frame allocations and 104 KiB of transfers including all eight optional disk frames.

The read-only handle comparison walks only mapped pages. It looks up each left page by guest page number on the right, compares bytes and software permissions, then reports any remaining right-only mappings. Allocation order has no effect. At most 18 pages per side participate, so a sparse 1 TiB address range needs the same bounded work as a 512 MiB range. No comparison buffer or additional guest frame is allocated. Output contains only page numbers, difference categories and a count.

Each assigned page owns a frame and a software read-only flag. The shell can change permissions on a contiguous range, including either fixed page. The kernel checks the end, bounds the count to 18 and resolves every page before changing any flag. Loads and unmaps check all affected permissions before mutation. Verification reads through a separate accessor. Closing or resetting a handle releases every page regardless of permissions. New frames start writable.

The shell can stage a nonempty MS5FS002 file in a stopped handle. Byte offsets use checked 64-bit decimal parsing so the final page of a 1 TiB plan is reachable. A transfer checks the exclusive end and resolves every touched page before copying or comparing. The 240-byte file limit bounds the check to two pages. The serialized call holds the handle throughout, so its mappings cannot change between validation and copying. No physical frame addresses cross the shell interface.

The serial diagnostic copies at most 120 bytes from read-only guest pages or a single sector of the stopped handle's attached RAM disk. Disk mode requires an explicit sector number and byte range. The shell checks capacity and bounds before starting the interpreter. No sector is executed on attach or open. Exit offsets are relative to the snapshot. A small software interpreter reads only this snapshot. It returns an input, output or halt event to the caller. Output resumes the interpreter with the same registers, instruction pointer and remaining instruction budget. Only printable bytes sent to virtual COM1 enter a 64-byte buffer. The shell displays it after a clean halt. A caller can pause after a bounded number of instructions. The handle retains the snapshot, registers, instruction pointer, buffered bytes and remaining budget. Each resume takes ownership and returns the session to the handle only on another pause. The total limit stays at 256 instructions. Paused handles reject concurrent starts and changes to memory, mappings or permissions. Stop, close, shell restart and interpreter faults discard pending output. No guest bytes are executed natively. This diagnostic exercises serial handling independently of VMX and SVM.

Each software session owns a separate 64-byte circular input queue. The shell validates the whole input and available space before appending. With divisor access and loopback disabled, an `IN AL, DX` event on virtual port 0x3F8 consumes the oldest byte. If the queue is empty the interpreter restores the instruction pointer and pauses without charging a step. Queuing input clears the waiting flag. Execution continues only on explicit resume. No physical port or host input device is involved.

Each session retains private line control, divisor bytes, FIFO enable, modem control and scratch state across pauses. Bit 7 of line control redirects both reads and writes at 0x3F8 and 0x3F9 to the divisor. A receive reset clears queued input. Output is captured immediately, so a transmit reset leaves it intact. Interrupt requests and unsupported register modes fault. No register operation reaches the physical UART.

Modem control bit 4 routes data writes to a private one-byte receiver or a 16-byte FIFO. Divisor access takes precedence. No loopback byte enters captured output. Empty reads return zero and never consume console input. A full receiver retains the oldest bytes and latches overrun until a status read. Switching loopback or FIFO mode clears the receiver and overrun. In loopback, status bits 5 and 6 stay set, bit 0 indicates local data and bit 1 reports overrun. The receive reset targets only the active queue.

In normal mode the read-only line status register at 0x3FD reports queued input in bit 0 and available output capacity in bits 5 and 6. These flags describe the session buffers. The diagnostic models no UART timing or interrupts. Status reads retire immediately even on an empty queue. `TEST AL, imm8` or `CMP AL, imm8` sets the modeled zero flag without changing AL. Short `JZ` and `JNZ` branches use that flag across pauses. Each poll and branch spends the same instruction budget as ordinary execution.

The kernel handle table keeps the last eight terminal software diagnostic events in RAM across handle closure and shell restart. Each record contains only a handle ID, a reason from a fixed enumeration, the last attempted instruction's relative byte offset and the retired instruction count. Recording the offset before fetching the opcode preserves the start of a truncated instruction. Preflight errors and temporary pauses leave history unchanged. Filtering applies after eviction. This history covers only the interpreter and carries no disk recovery state.

A kernel virtualization interface creates a VM handle, maps only its assigned guest pages, runs vCPUs and reports exits to a restricted worker per machine. Use separate VMX and SVM backends. Check firmware enablement, CPU support, memory headroom and disk locks before entering running state. Fail with a specific reason when unavailable.

The worker provides first-party UEFI firmware, ACPI tables, interrupt controller, timers, PCI, AHCI disk and optical devices, framebuffer, serial console and PS/2 input. Begin with serial boot, then bring up the graphical installer. Pass only selected disk, ISO and console handles. Route display and input through the compositor with a visible release shortcut. No network device in the initial profile.

### State and failure handling

- **Stopped → Starting → Running.** Validate settings and acquire resources. Release partial allocations on failure. Prevent concurrent starts.
- **Running ↔ Paused.** Stop vCPUs and drain pending device work. Retain memory and disk locks. On disk full, preserve pending writes and allow retry after space is restored.
- **Running → Stopping → Stopped.** Signal guest shutdown, drain writes, flush storage and release handles. A timeout leaves the user in control. Forced power-off warns of possible guest data loss.
- **Unexpected exit → Recovery required.** Reclaim host resources, mark the disk unclean and validate before restart. Preserve a diagnostic record without guest memory or document contents. Closing the manager window leaves running workers under service control.

## Delivery order

M1 runs ms5linux inside an external VM. M3 adds offline image management. M4 adds machine configuration and privileged backend prototypes. M5 proves execution on physical hosts. M6 qualifies the complete workflow. This order avoids requiring nested virtualization to develop the OS.
