# ms5linux implementation tasks

All milestone gates remain open. See [prototype evidence](BOOT.md). Follow [design.md](design.md) and [requirements.md](requirements.md). Close each item with a revision, reproducible test, result and known limitations. Apply [SPEC section 8](SPEC.md#8-engineering-requirements) to each component.

## M0 · Build foundation — OS-01

- [ ] Resolve the Nix boundary in R01, pin build tools and document the source and dependency audit.
- [x] Document the prototype x86-64 handoff, shell ABI, source layout and serial harness in [BOOT.md](BOOT.md).
- [x] Build the experimental EFI image and standalone dynamic VDI writer.
- [x] Pin the prototype Windows compiler, linker and Python binaries for [clean rebuilds](BOOT.md#pinned-clean-rebuild). Compare source and output inventories across temporary directories and include the report in local evidence. Verified on one host.
- [x] Independently relink all eleven standard guest executables on the pinned Windows host. Compare objects, executable bytes, packed programs and normalized maps. Include the maps in local evidence.
- [x] Trace compiler-reported Rust and embedded inputs for all eleven standard executables. Recompile and match each linked object, then compare dependency records across clean directories on the pinned Windows host.
- [ ] Compare unsigned payloads from two clean hosts.

## M1 · Persistent guest — OS-01

- [x] Install bootstrap page tables, a guarded stack and exception handlers. Exercise write protection, guard faults and NX in VirtualBox.
- [x] Enter the built-in serial shell at ring 3, validate syscall buffers and exercise periodic xAPIC interrupts.
- [x] Preempt two built-in ring-3 tasks on one CPU. Test distinct stack mappings, worker exit, three fault paths and shell restart.
- [x] Load a separate calculator from a read-only partition. Reuse its initial frames after exit, fault or rejected load. Exercise integer operations and damaged code in VirtualBox.
- [x] Launch calc, wc and grep by catalog name. Verify per-program damage rejection and read-only file snapshots.
- [x] Test copying, renaming and appending text files, including name collisions, capacity limits and cold restart.
- [x] Expand text storage to 32 files, flush records before publishing a generation, test capacity, recover from data-sector damage and boot an upgraded v1 fixture.
- [x] Cut VirtualBox power before and after both MS5FS002 flushes. Check generation recovery and unrelated file contents on cold boot.
- [x] Flush SATA on shell shutdown, request ACPI S5, verify VM power-off and read back the last overwrite on restart.
- [x] Verify all 17 sectors of each guest snapshot before acknowledging a save. Inject data and header mismatches and cut VirtualBox power around both flushes during ordinary writes and confirmed rollback.
- [ ] Test physical power loss and qualify migration from independently created previous-release disks.
- [x] Schedule four children on one CPU. Recycle private frames per slot and check stack, R12 and XMM15 preservation across preemption and independent fault handling.
- [x] Start two catalog applications together, report separate results and cancel incomplete launches before execution.
- [x] Allocate child frames dynamically from the remaining conventional memory below 4 GiB. Recover from a partial allocation and verify frame counts across launches, exits and faults.
- [x] Map and unmap up to 16 private pages per child. Test quotas, zeroed reuse, isolation across preemption and teardown with outstanding mappings.
- [x] Back child reservations on demand. Test shared zero reads, copy-on-write, direct first writes and failure after unmap alongside a healthy sibling.
- [x] Give the shell and children private thread-local pages. Verify FS offsets across timer switches, page faults, slot reuse and shell restart.
- [x] Discover up to eight additional native programs without rebuilding EFI. Initialize private thread-local data from each program header. Test damaged code, duplicate names and paired launches.
- [x] Expand the embedded shell to one through four executable pages at a separate base. Test two-page startup, worker allocation rollback, guarded stacks, shell restart and independent relinking while retaining the catalog format.
- [ ] Extend loading beyond fixed native images, implement standard executable TLS initialization and support extended register state.
- [x] Render the shell on the EFI framebuffer and use a US PS/2 keyboard. Compare startup and command screenshots with COM1 enabled and disabled.
- [x] Route PS/2 and COM1 receive interrupts through the VirtualBox I/O APIC. Test queue wraparound and overflow, live counters and a keyboard-only boot.
- [x] Complete AHCI reads, writes and flushes through interrupts on the VirtualBox ICH8 profile. Count completions per mutation and test lost flush notification with cold recovery.
- [x] Select US, UK and Dvorak PS/2 layouts, restore US with F1 and verify ASCII input at 800 by 600 and 1280 by 1024 alongside the default 1024 by 768 console.
- [x] Support UTF-8 over COM1 and F2 hexadecimal PS/2 entry, Backspace and persistent UTF-8 text with ASCII filenames.
- [x] Render Latin-1 and its 53 canonical accent pairs. Keep combining marks, paired regional indicators and common emoji sequences together on Backspace. Compare screenshots across line wrapping and editing.
- [x] Render the modern Greek alphabet with monotonic accents and final sigma. Exercise PS/2 input, grouped deletion and composed versus decomposed screenshots at both test resolutions.
- [x] Render all 11,172 modern Hangul syllables. Compare decompositions with Unicode data, exercise F2 input and grouped Backspace and match screenshots at both display sizes.
- [x] Compose modern Hangul with a Korean two-set PS/2 layout. Test all 11,172 syllables, shifted input, compound finals, vowel transitions and mid-line editing.
- [x] Add keyboard-controlled double-size text and high contrast to the boot console. Verify multilingual redraw, scrolling, grid geometry and restoration at both test resolutions.
- [x] Save and restore console size and contrast on guest disks. Exercise cold restart, unchanged saves, a full file table, invalid records, default fallback and live RAM storage.
- [x] Persist any of the five keyboard layouts independently of display settings. Test named saves, cold-boot PS/2 input, F1 recovery, manual reload, full storage, malformed records and live sessions.
- [ ] Implement full Unicode grapheme segmentation, wider script coverage and live display mode switching.
- [ ] Implement verified EFI boot and broader device routing.
- [x] Exercise AHCI port zero, marker flush, cold restart and an untouched-copy control on one VirtualBox host.
- [x] Recover all missing names in one confirmed save. Cover stale confirmations, rename preservation, full tables and a 24-file disk archive in `tools/live_smoke.py`.
- [x] Browse missing names from the previous snapshot and open a recovery draft. Test cancellation, full-size recovery, snapshot expiry and navigation in `tools/live_smoke.py`.
- [x] Read full files and toggle the previous snapshot in the browser. Test missing entries, read-only behavior, 240-byte contents and preserved filters in `tools/live_smoke.py`.
- [x] Confirm browser deletion by name and preserve selection on cancellation. Check filtered results, read-only views and recovery in `tools/live_smoke.py`.
- [x] Copy and rename browser selections and copy a previous version under a new name. Test collisions, cancellation, invalid names and full storage in `tools/live_smoke.py`.
- [x] Filter the local browser by name or content with `files TEXT`. Check paging, editing, case sensitivity and late Unicode matches in `tools/live_smoke.py`.
- [x] Browse local files with F6, preview text and open the selected file for editing. Check empty volumes, sorted pages, wraparound, edits and snapshot order in `tools/live_smoke.py`.
- [x] Create and edit single-line files up to 240 bytes. Reject duplicate names and leave no file on cancellation. Exercise Unicode insertion, unchanged saves, cancellation, literal commands and overflow in `tools/live_smoke.py`.
- [x] Browse commands with F5 and arrows at an empty prompt. Test serial navigation and cancellation plus PS/2 Escape in `tools/live_smoke.py`.
- [x] Show live shortcuts at startup and support `menu` on persistent boots. Exercise all ten shortcuts in `tools/live_smoke.py` and the calculator on a VDI in `tools/smoke.py`.
- [x] Complete shell commands and context-specific names using Tab. Test shared prefixes, exact matches, program extensions, previous snapshots, VM plan filtering and history recall.
- [x] Edit UTF-8 commands in place with PS/2 and COM1 navigation, grouped deletion and insertion. Reject unsupported serial sequences before execution.
- [x] Recall seven shell commands with PS/2 arrows and serial Ctrl-P and Ctrl-N. Check wraparound, draft restoration, UTF-8 editing, invalid input exclusion and shell restart.
- [x] Report guest file slots and text capacity with df, du and stat. Test Unicode byte lengths, full tables, previous snapshots, disk restart and RAM sessions. Keep help output within the syscall limit.
- [x] Rank guest rows by signed decimal prefixes and count adjacent runs. Test equal keys, Unicode, 32-row counts, full-volume ranking and rejected redirects.
- [x] Select and reorder fields and sum unsigned values in guest awk pipelines. Verify custom separators, UTF-8, empty streams, invalid selectors, overflow, redirected totals and full-volume accounting.
- [x] Expand filenames from pipeline rows with xargs cat, sort and du. Test repeated names, snapshot isolation, chained expansion, invalid arguments, full-volume reads and failed redirection.
- [x] Substitute literal UTF-8 text in pipelines with sed. Test first and global matches, deletion, previous-snapshot input, redirection, capacity limits and recovery after rejection.
- [x] Match literal rows, select UTF-8 ranges and count lines, words, bytes or code points in built-in pipelines. Verify empty selections, redirected counts, snapshot preservation and a full disk after restart.
- [x] Save built-in pipeline output with > and >> and join rows with paste -s. Test aliasing, invalid output, full-volume overwrite, cold restart and RAM sessions.
- [x] Filter guest listings and single-line files with sort, head and tail. Check previous snapshots, duplicates, invalid stages, full-volume restart and live UTF-8 output.
- [x] Extract a single range of Unicode code points or delimited fields with cut. Test empty fields, invalid bounds, RAM history and a full disk after restart.
- [x] Search current guest filenames and text, preview literal UTF-8 substitutions and commit a complete replacement in the existing slot. Test rejected edits, RAM sessions and cold boot persistence.
- [x] Compare guest file snapshots by name and preview an in-place revert on a full volume. Reject missing and stale confirmations and verify both versions after cold boot.
- [x] List, inspect and restore one file from the previous guest snapshot. Exercise UTF-8, overwrite and deletion, full storage, cold restart, damaged snapshots and RAM-only recovery isolation.
- [x] Test named text files, overwrite, deletion, full volume and single-snapshot recovery through the ring-3 shell.
- [x] Repair a single damaged guest snapshot after confirmation. Verify byte identity and cold boot from the repaired slot at full capacity.
- [x] Preview and confirm a complete guest file-table rollback. Test undo, shell restart, full storage, damaged history, cold boot and RAM-only operation.
- [x] Keep folders and large files under `/home` in a checksummed copy-on-write volume, on disk and in RAM. Replay each write of random change histories with lost, reordered and torn sectors. Fill, damage and starve volumes, and read each volume with a second implementation in `tools/test_volume.py`.
- [x] Run every folder command on the live ISO and on a disk. Restart, fill the disk, flip bits in a file and in a header, boot a disk without a home partition and compare the files on the host in `tools/folder_smoke.py`.
- [x] Cut VirtualBox power around both flushes while a file replaces another one in a different folder. Require the state before or after the move.
- [x] Carry the home volume through settings recovery and archive imports, report its condition and copy files out of a stopped disk with `tools/home.py`, including intact files next to damaged ones.
- [x] Run shell pipelines over files with any number of rows up to 4 MiB, with quoted names, wildcards and path completion.
- [x] Leave an unmapped page below the kernel call stack. Measure its use with folders nested 32 levels deep.
- [ ] Add owners, permissions, links, quotas, encryption and user-visible snapshots to the home volume. Move large copies out of the kernel call.
- [ ] Shut down with several sessions open. Repeat [R02](REMEDIATIONS.md) with an isolated shell and second host.
- [x] Package local experimental VDIs, revision, manifests, serial logs, display captures and file hashes.
- [ ] Publish the experimental VDI with exact VirtualBox settings and serial logs.

## M2 · Installation and recovery — OS-02

- [x] Build a reproducible UEFI live ISO with embedded programs and a RAM filesystem. Verify diskless boot, shell restart, ACPI shutdown and preservation of a marked control VDI.
- [x] Install a fixed GPT layout from a separate offline EFI installer onto a newly provisioned 64 GiB VDI. Require target ID confirmation, reject conflicts and boot twice without the ISO.
- [x] Interrupt after the payload flush, resume with the original marker and verify every allocated block against the plan. Compare a marked second disk before and after.
- [x] Boot a separate recovery ISO with a disposable 64 GiB clone. Inspect either valid filesystem generation in RAM, fall back to the backup GPT and reject ambiguous sources. Verify guest edits are volatile.
- [x] Preview recovery snapshot counts and UTF-8 byte totals before selection. Page through filenames on request and verify cancellation leaves the disk unchanged.
- [x] Show matched and pending nonzero sectors before installer confirmation. Bind approval to the exact pending plan records and verify counts across interrupted VirtualBox installs.
- [ ] Add general disk identification and selection, partition planning, account setup and a recovery entry. Qualify unmarked blank disks, occupied and encrypted volumes, swapped devices and ambiguous hardware.
- [x] Resume a matching interrupted installation on a separately identified dynamic VDI. Reopen the profile, confirm the new ID, verify the source digest and cold boot the clone twice without the ISO.
- [x] Inspect both MS5FS002 snapshots offline and restore either valid generation to a fresh bootable VDI. Rehearse recovery from the backup GPT with damaged boot and application sectors and verify source preservation.
- [x] Verify standard VDI system regions offline against the current build independently of writable guest files. Report per-region hashes and the first differing sector. Test fixed and dynamic images and an installed guest after cold restart.
- [x] Compare snapshot filenames and recover selected older files alongside current documents on a new VDI. Boot both versions together and check the source digest.
- [ ] Implement store verification, profile changes, generation rollback and interrupted-install recovery.
- [x] Inject host block I/O errors at every planned write and flush. Reread the payload and both GPT headers before consuming the preparation marker.
- [x] Cut VirtualBox power at all four installer flushes, detect a simulated missing EFI sector and verify recovery with an unchanged control VDI.
- [x] Inspect prepared and interrupted targets offline. Simulate partial writes and cache loss at installer I/O boundaries. Boot the regular installer against torn payload, GPT and MBR fixtures and a partially retained payload. Compare the control disk after each attached boot.
- [x] Cut VirtualBox power at six individual sector writes before the first flush, one of them in the home volume. Compare the target and unrelated control disk after each interruption and resume with the ordinary installer.
- [ ] Qualify real device cache behavior and power loss separately.

## M3 · Desktop and disk images — OS-03, VM-01, VM-02

- [x] Run a graphical desktop as one ring-3 task with a private back buffer, guarded stack and separate code and data permissions. Return to the text console after a fault, free every page and reopen on request. Exercise with `probe-desktop` in `tools/desktop_smoke.py`.
- [x] Compose damaged rectangles with glass title bars, shadows, taskbar, launch menu with search, live previews, Alt+Tab, edge snapping, resizing and show desktop. Test pointer and keyboard paths in `tools/test_desktop.py`.
- [x] Draw an original dragon emblem, four procedural wallpapers, application icons and an antialiased font at 100, 125, 150 and 200 percent. Check color contrast and reach every Settings control with Tab.
- [x] Edit notes with selection, clipboard, undo and unsaved-change prompts. Browse, search, copy, rename, delete and restore files. Cover full volumes, name conflicts and 240-byte limits.
- [x] Browse folders with multiple selection, drag and drop, clipboard, context menus, search in names and contents, trash, undo and a choice for every name clash.
- [x] Edit text files of up to 4 MB with find and replace. Keep line endings and byte order marks, refuse binary files and detect changes by other programs before saving.
- [x] Save a draft of unsaved text every few seconds and offer it after a crash. Verify with `probe-desktop` in VirtualBox.
- [x] Tell the user on the desktop when a volume was repaired or is damaged, and check every file from Settings.
- [x] Calculate in decimal with 32 significant digits and on 64-bit values in four bases. Compare 60 random expressions with Python's decimal module.
- [x] Create, edit, rename and delete VM plans in a window using the shell's limits and record format. Explain missing virtualization and keep Start disabled.
- [x] Share the shell between COM1, the text console and a resizable Terminal window. Pass the live command suite with the desktop open.
- [x] Decode a PS/2 wheel mouse and follow the uncaptured host pointer under VirtualBox. Reach the first and last pixel of each edge.
- [x] Save desktop settings and optionally open the desktop at startup on an installed disk. Verify both after a cold boot.
- [x] Send identical input to VirtualBox and to the same desktop on the build host. Require 27 frames at four display sizes to match pixel for pixel outside the clock, dates, free space and host CPU text.
- [ ] Complete OS-03. Add offline login and lock, screen reader output, magnifier, reduced motion, sticky keys and sound. Try the workflows with people who use assistive technology.
- [ ] Run each application in its own task, so a crash closes only one window.
- [ ] Add licensed wallpapers with recorded sources, user imports, several windows per application, drag and drop between applications and more scripts.
- [x] Share a host-side fixed and dynamic VDI codec across builds and offline editing. Test zero reads, corrupt maps, alias locking, independent clones, publication failures and VirtualBox boots.
- [x] Journal offline 512-byte writes, allocate dynamic blocks and recover interrupted host editor writes on fixed and dynamic VDIs. Verify replay, alias exclusion and VirtualBox marker persistence.
- [x] Create and clone managed VDIs without a VM. Preview host allocation, convert between fixed and dynamic storage, omit allocated zero blocks and verify independent cold boots after attaching by UUID.
- [x] Report host allocation, VDI length and virtual capacity separately in the host manager. Estimate growth and dynamic clone space, then verify against real conversion and journal replay.
- [x] Estimate initial and fully allocated VDI lengths for individual guest plans and total valid saved plans with `vm space`. Compare installer size with a host import.
- [x] Share VDI allocation reports between the standalone editor and manager. Check compact savings against a bootable copy and refuse scans with pending writes.
- [x] Preview standalone VDI clones and compact fixed or dynamic sources by omitting zero blocks. Verify destination space, independent UUIDs, logical equality and cold boot persistence.
- [x] Grow standalone, managed and profile disk clones without modifying the source. Check fixed allocation, sparse extensions, restart and VirtualBox capacity.
- [x] Verify larger standalone and managed clones against their source. Check original data, zero extension, distinct UUIDs and bounded difference reports.
- [x] Compare stopped fixed and dynamic VDIs by path or managed UUID. Check logical equality, sector ranges, independent guest edits and cold boot after journal replay.
- [x] Detach and reattach volatile disks between stopped guest handles. Check single ownership, capacity matching, confirmed discard, slot exhaustion and restart cleanup.
- [x] Create, inspect, clone and compare detached RAM disks without opening a VM. Exercise sparse order, clone isolation, allocation failure and maximum capacity.
- [x] Grow a detached guest disk by cloning it. Verify zero extension, independent frames and capacity after cold restore.
- [x] Patch, verify and clear detached sectors directly. Check matching confirmations, frame reclamation and a full disk through archive export and reimport.
- [x] Archive detached RAM disks in one MS5FS002 snapshot. Restore after cold boot and verify independent encoding, full storage, collisions, missing parts and damaged data.
- [x] Export guest RAM disk archives as standalone fixed and dynamic VDIs. Import compatible VDIs into a rebuilt guest and verify sector contents on boot.
- [x] Preview and confirm an atomic guest archive replacement. Reuse slots on full volumes and recover the prior disk after cold restart.
- [x] Expand sparse RAM disks to 64 nonzero sectors and retain up to 11 in the existing archive format. Verify partial clone cleanup, frame release, full-root persistence and host conversion.
- [x] Save up to 64 sparse sectors in compact archives. Verify guest and host conversion, cold restore and dense overflow refusal.
- [x] Preview guest archive space and compact a saved disk on a full filesystem. Compare both generations after cold restart.
- [ ] Connect live block allocation and flushes to the VM backend. Qualify physical power loss, space accounting and disk detach in the guest manager.
- [ ] Preinstall the manager and disk editor. Complete the offline disk suite on a host with virtualization disabled.

## M4 · Workstation and VM setup — OS-04, VM-03

- [x] Implement MS5P draft framing in freestanding Rust and a Python host reference. Check shared byte vectors, serial boundaries, relay budgets and bounded in-memory DATA assembly on the host.
- [x] Simulate R05 single-frame custody on the development host. Persist pending messages and receipts, recover after process exit, exercise clock discontinuity and quota refusal, and verify one inbox entry after a lost receipt.
- [x] Schedule host custody retries with persistent jittered backoff, per-destination priority rotation, link-size filtering and a shared offline switch. Test concurrent reservation, rollback and migration of version 1 queues.
- [x] Persist out-of-order DATA fragments in the host custody simulation. Resume absent indices after restart, schedule retries per fragment, and commit one inbox entry before returning a receipt. Test migration and the 256 KiB limit.
- [x] Select simulated MS5P routes with direct preference, expiring advertisements, link limits, revocation, cost and dial consent. Test three hops, a partition, a lost receipt and unavailable phone and cable paths.
- [x] Ship an offline MS5P file inspector in the native catalog. Exercise the shared datagram and serial fixtures in ring 3, reject malformed records and support host recovery from the prior four-program disk layout.
- [x] Limit new remote fragments per origin in the host simulation. Persist rate limits across restart and deletion, bound the origin table and preserve partial messages during migration.
- [x] Suppress late remote fragments after deletion and expiry reclamation in the host model. Test bounded history, clock changes, rollback and version 4 migration.
- [x] Persist a cumulative route budget in the offline MS5P simulator. Charge fragment reservations and retries atomically. Test competing destinations, cheaper fallback, rollback and version 5 migration.
- [x] Resume partial MS5P transfers from the next hop's simulated inventory. Preserve route policy, retry deadlines and charges across relay restart. Test lost receipts and the 256-fragment boundary.
- [x] Limit aggregate outgoing DATA bytes in the offline MS5P simulator. Share credit across destinations, retries and relay traffic. Test concurrent reservations, clock changes, exact refill, rollback and version 6 migration.
- [x] Preview one MS5P relay hop in the preinstalled guest inspector. Check payload limits, elapsed milliseconds, encoded lengths, exhausted budgets and unchanged captures on live and persistent boots.
- [x] Report fragment progress, remaining lifetime and the last accepted custody or recipient notice in the offline MS5P model. Test read-only inspection, rollback, restart and version 7 migration.
- [x] Preview advertised paths, policy decisions and the next eligible MS5P fragment in one read-only local snapshot. Verify dispatch consistency and stale previews.
- [x] Preview the next missing fragment for a simulated MS5P contact. Check read-only snapshots, relay restart, consent, expiry, concurrent budget changes and the 256-fragment boundary.
- [x] Split new DATA objects in Rust and Python. Preview guest transmission sizes and commit complete local messages atomically in the host simulator. Test the shared vector, retries, rollback and restart.
- [x] Persist a simulated relay payload limit. Check it before custody and forwarding, skip incompatible contacts before charging and preserve committed data across changes. Test version 8 migration.
- [x] Run the three-node R05 outage drill against temporary stores and serial DATA frames. Record restart, loss, expiry, unavailable links, contact times, goodput and costs in the evidence package.
- [x] Run R05 relay and recipient admission in child processes. Verify partial restart, final-fragment rollback, custody recovery and a single inbox copy after abrupt exits.
- [x] Persist shared MS5P custody quotas and report available slots. Check the local reserve, policy changes, partial completion, rollback and version 9 migration.
- [x] Check peer custody quotas before charging a simulated transfer. Test cross-destination limits, fallback, partial completion, lost receipts and read-only expiry.
- [x] Check peer admission rates before reserving a simulated transfer. Report the shortest wait, preserve receipt retries and test origin table saturation and exact refill.
- [x] Skip expired and retired peer IDs before charging simulated transfers. Check active message metadata, replay boundaries, restart, alternate work and independent origins.
- [ ] Integrate AF_MS5P sockets and an authenticated service after selecting protected payload formats. Test persistent custody, per-origin quotas, replay suppression and recipient receipts under the R05 outage scenarios.
- [ ] Complete browser, media, office, development tools, printers and backup workflows. Run NAS and MS5P suites with and without a usable link.
- [ ] Qualify physical storage, graphics, input, power and network devices. Complete independent review before sensitive use.
- [x] Create and review stopped machine profiles on the development host. Save CPU, RAM, VDI identity, read-only ISO and boot order. Test cancellation, process restart, media changes and two external boots.
- [x] Add host manager presets for a prepared 64 GiB installer disk and an independent recovery clone. Reopen saved profiles in separate processes, install offline, eject the ISO and verify both recovery generations on the external host.
- [x] Browse changed bytes on detached RAM disks in sector order. Test reversed disks, identical clones and zero extension.
- [x] Skip empty RAM disk pages in either direction, including wraparound and cleared sectors.
- [x] Inspect attached and detached RAM disk sectors in a read-only hex and ASCII viewer. Check sparse reads and disk boundaries.
- [x] Compare previous disk archives with current sectors and open a previous copy from the console registry.
- [x] Select a matching saved disk in the registry and open a private RAM copy. Test cancel, mismatched capacity and damaged archives.
- [x] Browse saved VM plans in a paged console registry, inspect settings and open a stopped handle by selection.
- [x] Adjust CPU, RAM and disk choices in the guest VM wizard and preview initial and maximum VDI size before saving.
- [x] Preview and save offline live, dynamic, fixed and install presets from `vm wizard NAME`. Reject name conflicts and a full table.
- [x] Save and list VM plans in the guest shell. Import a reviewed plan from a stopped VDI on the development host, install onto the new target and verify persistence across external cold boots.
- [x] Discover plans on a stopped guest VDI, compare space estimates with the guest and flag resource, media and name conflicts before import.
- [x] Select a host ISO and boot priority when importing a fixed or dynamic plan. Reject stale media and boot order confirmations. Boot the live ISO externally and compare both disks and the ISO after shutdown.
- [x] Import a guest plan under a chosen host name and attach a matching detached disk by UUID. Bind confirmation to disk contents and verify the original marker after cold boot.
- [x] Persist diskless live plans, require a host-selected ISO on import and boot externally without allocating a VDI.
- [x] Check registered host profiles together. Verify media, preserve one-time boot settings, compare shared resource demand and account for remaining VDI growth separately per filesystem.
- [x] Compare selected VM groups in the guest and host manager. Check per-VM video reserves, mixed disk growth, duplicate and invalid names, full-volume selection and host agreement after clone restart.
- [x] Compare named or aggregate VM plans against explicit vCPU, RAM and VDI budgets. Verify exact fits, shortfalls, malformed inputs, cold restart and a full live volume.
- [x] Include host and per-VM video reserves in guest fit checks and host group reports. Check shortages below the reserve and exact fits after restart.
- [x] Project combined CPU, RAM with reserves and VDI sizes before saving a guest plan. Flag host name conflicts and full file tables.
- [x] Preview and update an existing guest VM plan in place. Test invalid records, full file tables, restart persistence and installation from the edited plan.
- [x] Save persistent and one-time boot choices together on creation and guest plan import. Bind new disk UUIDs after publication, check changed confirmations and exercise an ISO-first installer handoff with persistent disk priority.
- [x] Persist a one-time boot medium per stopped host profile. Verify attachment identity, isolate choices across VMs and test interrupted consumption and an external installer boot.
- [x] Audit saved VM plans in the guest before import. Report malformed records and case-insensitive name groups. Verify a full RAM volume and agreement with host discovery after cold boot.
- [x] Rename a stopped host profile in place. Verify stable IDs, disk references, firmware, pending boot priority, interrupted edits and cold boot under the new name.
- [x] Clone stopped host profiles with independent fixed or dynamic disks. Preserve persistent boot settings, isolate firmware and one-time overrides, and test interrupted publication and cold restart.
- [x] Store bounded firmware test variables per stopped profile on the host. Check namespace isolation, clone independence and interrupted updates.
- [x] Preview, save and update archives from stopped handles without detaching. Bind confirmation to the source type and verify the edited disk after cold boot.
- [x] Open a stopped guest plan directly with a matching current or previous RAM disk archive. Check isolation, full detached storage and compact disk recovery after cold boot.
- [x] Report guest-visible VMX, SVM and NPT capabilities in the shell. Keep offline planning usable when nested virtualization is hidden.
- [ ] Integrate the registry and creation wizard into the guest desktop, isolate firmware variables per VM and qualify host restart with a bootable installer ISO.
- [x] Open, list and release stopped kernel VM handles with two private pages. Test stale IDs, slot exhaustion, partial allocation, page bounds and shell restart cleanup.
- [x] Map, list and unmap bounded private page ranges on stopped handles. Check overlap, gaps, allocation failure, stale IDs and zeroing after reuse.
- [x] Load and verify bounded files in stopped VM memory. Test page crossings, failed writes across holes, 64-bit offsets, independent handles and cold boot.
- [x] Copy stopped guest handles with independent private frames, sparse mappings and page permissions. Test allocation rollback, source closure, cross-page edits and high offsets.
- [x] Compare stopped VM memory by guest page number and report mapping, content and permission differences. Test reversed allocation order, sparse high addresses and cross-page edits.
- [x] Protect stopped VM page ranges in software. Test cross-page writes, unmapping, verification, permission rollback on gaps and handle reuse.
- [x] Exercise virtual COM1 output and halt events in a bounded x86 software interpreter. Test read-only fetch across pages, denied ports, malformed input and instruction limits.
- [x] Pause, resume and stop per-handle serial diagnostics. Retain the total instruction limit and pending output, block conflicting mutations and isolate simultaneous sessions.
- [x] Queue virtual COM1 input independently per software session. Check empty reads, bounded input, pause and resume, queue wraparound and isolation across handles.
- [x] Retain eight software diagnostic exits without guest payloads. Test fault offsets, completed counts, eviction, filtering, handle closure and shell restart.
- [x] Poll virtual COM1 line status in the software diagnostic. Test conditional branches, queue preservation, output capacity, polling limits and exit records on live boots.
- [x] Model polling COM1 initialization in software. Verify the kernel startup sequence, private divisor and scratch state, FIFO reset and unsupported modes.
- [x] Exercise binary COM1 loopback and byte comparisons across pauses. Check FIFO overflow, reset, input isolation and live disk diagnostics.
- [x] Run bounded serial diagnostics from attached sectors. Test range errors, pause isolation, exit offsets and a compact disk after export, reimport and cold boot.
- [ ] Implement hardware guest memory isolation and vCPU exits. Demonstrate serial output on each proposed CPU backend separately.

## M5 · Execution and compatibility — OS-05, VM-04 to VM-06

- [x] Transfer 512-byte sectors between stopped VM memory and a private sparse RAM disk. Test capacity, slot reuse, protected destinations, copy isolation and volatile teardown.
- [ ] Build guest firmware, virtual devices, restricted workers, console and lifecycle controls. Boot the M2 ISO and install to a fresh dynamic disk.
- [x] Track new host-manager disks independently of profiles. Reattach a detached disk by UUID, boot an unregistered recovery clone in a new profile and test confirmed Windows removal with unchanged source and ISO.
- [x] Reconcile interrupted host disk publication and confirmed removal under the registry lock. Test forced process exit on fixed and dynamic VDIs, replacement files, abandoned confirmations and registry write errors.
- [x] Recover a fully verified staged VDI in place after the creation intent is saved. Reopen fixed and dynamic disks by UUID and boot a recovered clone in VirtualBox. Check source and optical media preservation after confirmed removal.
- [x] Discover and explicitly copy completed VDIs left before the host creation intent. Test fixed and dynamic copies, preserve unverified originals and reject incomplete stages. Boot a salvaged dynamic copy twice on the external host.
- [x] Detect pending host-editor writes in the managed inventory and replay a reviewed sector under lock. Test interrupted allocation, storage exhaustion, invalid journals and persistence through an external cold boot.
- [x] Interrupt fixed and dynamic clone writes before and after the editor publishes a staged name. Refuse scratch-only files and unexpected links. Salvage independent copies during cleanup and verify persistence on external cold boot.
- [x] List validated guest archives by snapshot and remove one confirmed archive in a single commit. Check full storage, similarly named files, detached copies and previous-version recovery on cold boot.
- [ ] Qualify reference checks across external managers, physical power loss and guest-side disk deletion.
- [ ] Pass the host execution, recovery and removal suites in [TESTING.md](TESTING.md). Repeat with fixed storage.
- [ ] Implement and qualify Linux, Windows and macOS application paths separately. Record per-version gaps and overhead.

## M6 · Release qualification — OS-06, VM-01 to VM-06

- [x] Package the live ISO, portable diskless VirtualBox profile, SHA-256 and keyboard playtest instructions locally. Test a relocated copy with COM1 disabled.

- [ ] Repeat all mandatory workflows on each claimed profile. Publish measured hardware needs and unsupported combinations.
- [ ] Complete migration, restore, accessibility, long-running usage and independent security reviews including VM isolation.
- [ ] Verify signed ISO and VDI downloads on a second host. Publish manifests, test evidence and recovery instructions. Keep incomplete builds experimental.
