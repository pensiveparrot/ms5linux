# ms5linux implementation specification

Draft 0.3 • Proposed architecture • [Boot prototype status](BOOT.md)

**Build every system component and bundled application from scratch.** For each problem, choose the best language for the workload, explore an original improvement and show why the selected solution wins. A developer new to the project must be able to trace its behavior, explain its failure modes and understand the risks. [Section 8](#8-engineering-requirements) makes these obligations part of acceptance.

## 1. Product contract

A user should be able to try the live environment, install offline on a blank PC, migrate personal data, connect to a NAS, work on documents, browse, develop software, play media and recover from a failed update without another OS. The same release must ship as a VirtualBox disk. Preserve a usable local desktop and essential tools when DNS, external accounts and Internet access are unavailable.

Universal replacement is the long-term objective. Every claimed workload needs a named version, machine, test and result. Unknown hardware, proprietary services, future programs and arbitrary combinations cannot be certified in advance. Publish unsupported combinations prominently. A bootable demo alone cannot qualify as a daily driver.

The desktop must also host virtual machines on supported hardware. See [hardware and acceptance requirements](requirements.md), [system design](design.md) and [implementation tasks](tasks.md). The external VirtualBox guest milestone remains independent of native hosting.

### Source boundary

- Write the loader, kernel, drivers, runtimes, libc, math library, shell, graphical stack, fonts or original glyph designs, parsers, codecs, network stack, package system, translation layers and bundled applications in this project. Reuse first-party components across applications. No vendored implementations, binary system components, external runtime libraries, embedded browser engines or wrappers around existing apps.
- Use public specifications, observed behavior and independently authored conformance fixtures. Keep provenance for every source directory. Separate behavior documentation from implementation where clean-room work is needed.
- Initial host compilers, linkers, Nix, VM software, test peers and reference systems are development tools. Pin versions and record their inputs. Inspect link maps for implicit compiler runtimes, startup objects and dynamic imports. Supply first-party equivalents before shipping. Plan a self-hosted compiler, assembler, linker and debugger with a reproducible bootstrap.
- Treat machine firmware, microcode and physical modems as platform prerequisites. List required versions. Exclude devices needing bundled proprietary drivers from the strict image. Record licensed artwork as data. User-installed third-party applications and their private dependencies stay outside the base system.
- **Package management is the only exception.** The owner decided on 23 December 2026: no external libraries, except for package management. Upstream Nix and its dependency closure may therefore ship in the guest, enumerated, pinned and confined to the package manager. No other component may link, load or call them. The base system must build, boot and pass its tests without the package manager. An independent implementation of the Nix semantics can replace it later.

## 2. System boundaries and boot

Start with little-endian x86-64, UEFI, GPT and 4 KiB pages. Add AArch64 after isolating architecture-specific context, page table, interrupt and atomic operations. Maintain separate machine profiles for virtual and physical platforms.

1. The first-party EFI loader reads a signed generation manifest from the EFI system partition, verifies kernel and initial filesystem, records the framebuffer, memory map, ACPI tables and boot reason, then exits firmware boot services. Keep two independently bootable generations and a recovery entry.
2. Map the kernel with separate executable and writable regions. Establish exception handlers, guarded stacks, page allocation, timers, interrupt routing and a serial log before enabling secondary CPUs. Report a machine-readable failure code at each boundary.
3. Start the scheduler, device discovery, root filesystem and first user process. The supervisor starts storage, logging, authentication, networking, graphics and login in dependency order. A graphics failure must leave an accessible local console. Bound restart attempts and expose service diagnostics.
4. Mark a generation healthy only after root storage, login and a session probe succeed. After two failed boots offer rollback. Never roll back user documents silently. Keep data migrations journaled and versioned.
5. On shutdown reject new sessions, notify applications, drain writes, flush devices and request platform power-off. Test restart, power loss and forced shutdown independently.

### Kernel interfaces

- Use a modular kernel with isolated user services for complex protocol parsing, media, printing and GUI policy. Keep interrupt handling, scheduling, address spaces, syscall dispatch, device arbitration and access checks in the kernel. Version each service interface and reject malformed or unsupported messages.
- Provide preemptive scheduling, per-CPU queues, affinity, priorities, fair sharing, bounded real-time reservations, priority inheritance, high-resolution clocks and CPU accounting. Test starvation under simultaneous builds, playback and input.
- Implement physical page accounting, virtual memory, copy-on-write, shared mappings, page cache, demand paging, swap encryption, pressure notifications, quotas and out-of-memory recovery. Validate every user range and length before access. Keep kernel memory inaccessible to user mappings.
- Define process, thread, credential, namespace, handle, signal, timer, pipe, socket and event objects. Handles carry explicit rights. Transfer only requested rights over IPC. Support polling, cancellation and deadlines. Specify close, fork, exec, duplication and concurrent teardown semantics in executable tests.
- Implement a VFS with mount namespaces, links, locks, permissions, ACLs, extended attributes, sparse files, memory mapping, notifications, durable rename and flush. Start with RAM storage and FAT32 for EFI. Add a journaled native filesystem with checksummed metadata, repair, snapshots, quotas and encryption. Support ext4, exFAT and NTFS exchange in read-only mode until write recovery passes.
- Expose process and device information, kernel events, resource controls, container isolation, tracing, crash dumps with redaction, debugging and virtualization interfaces. Require privilege for cross-process inspection. Document stable application interfaces separately from internal driver interfaces.

### Hardware enablement

Start with serial, EFI framebuffer, PS/2 input, PCI enumeration, AHCI SATA and an emulated Intel gigabit NIC. Add a native virtual graphics driver, USB xHCI and HID, virtual audio, dynamic resolution and time synchronization. No Guest Additions dependency. Test fallback paths with acceleration disabled.

Physical milestones cover ACPI, APIC, IOMMU, NVMe, SATA, removable storage, USB hotplug, integrated and discrete GPU acceleration, Ethernet, Wi-Fi, Bluetooth, cellular, speakers, headsets, microphones, cameras, touchpads, touchscreens, controllers, printers, scanners and docks. Track device IDs and firmware revisions. Require battery reporting, thermal protection, fan policy, suspend, hibernate, wake, lid handling and safe eject. A passing VM proves only the virtual profile.

## 3. Application compatibility

Select an ABI at exec time from validated headers, architecture and subsystem metadata. Record the process personality in kernel state. Give each personality its own syscall numbering, structure layouts, error conversion, exception delivery and object semantics. Route all requests through the same authorization checks. Keep UI frameworks, library translation and instruction translation in restricted user processes.

- **Linux.** Load ELF and interpreters, implement relocations, TLS, auxiliary vectors, vDSO behavior, signals, futexes, epoll, io_uring, sockets, ioctl families, procfs, sysfs, namespaces and cgroups. Start with static binaries, then dynamic binaries, graphical clients, containers and development workloads. Provide independently implemented C and desktop ABI libraries.
- **Windows.** Load PE32 and PE32+, handle imports, relocations, thread-local state, structured exceptions, NT handles, waits, registry, services, drive mappings, case rules, named pipes and process startup. Build compatible Win32, COM, text, graphics, audio, networking, managed runtime and Direct3D interfaces. Isolate application prefixes. Verify installers, updates and uninstall as well as launch.
- **macOS.** Select Mach-O or universal slices, resolve dynamic loader metadata and implement Mach ports, messages, tasks, BSD calls, dispatch, Objective-C and Swift runtime behavior, application bundles, preferences, Cocoa-style frameworks and Metal translation. Implement cross-ISA translation for ARM64 applications on x86-64 and the reverse. Test atomics, memory ordering, exceptions and generated code invalidation.
- Translate X11, Wayland and foreign display APIs into compositor surfaces. Map GPU commands to validated first-party graphics interfaces. Preserve clipboard permissions, input methods, accessibility, scaling, file associations and audio routing.
- Never load arbitrary foreign kernel drivers into the host kernel. Track driver-bound products, DRM, anti-cheat, vendor entitlements, unavailable frameworks and hardware dependencies individually. Report precise failures without bypassing authorization or redistributing proprietary platform files.
- Test each app from installation through opening a real document, editing, saving, quitting, reopening and removal. Record native, translated, partial, blocked, failed or untested status per operation and architecture.

## 4. Nix, installation and maintenance

Implement a first-party evaluator for the Nix language, lazy values, imports, attribute sets, functions, derivations and locked inputs. Define compatibility against a pinned upstream release. Compare successful evaluation, errors, store paths, output hashes, NAR serialization, references and profile behavior against that release. Publish unsupported builtins and platform differences.

The store daemon owns /nix/store. Build in disposable environments with declared inputs, controlled clocks and no default network. Verify cache signatures and content, reject incomplete downloads, track roots and retain the running and recovery generations. Switch profiles atomically. Never collect referenced outputs. Separate native packages from Linux compatibility packages. No upstream binary substitutes in the strict base image.

Provide a graphical software center and matching terminal operations for search, install, remove, pin, upgrade, history, rollback, repair, offline import and garbage collection. Show download size, installed size, provenance, permissions and pending restarts. Require authentication for system changes. Support per-user profiles without system write access.

### Installer transaction

1. Boot live media into language, keyboard, accessibility, time zone and try/install choices. Offer spoken guidance, keyboard-only control and an offline path.
2. Probe CPU, RAM, graphics, network and disks. Display model, serial suffix, capacity, partition layout, encryption state and missing drivers. Exclude the running medium. Fail safely on ambiguous device identity.
3. Offer blank-disk installation, manual partitioning and side-by-side installation where resizing is proven safe. Show changes and backup guidance. Require explicit erase confirmation naming the target. Recheck disk identity before writing. Never autoformat an unknown volume.
4. Create or reuse EFI storage without deleting unrelated boot entries. Configure encrypted system and home storage, recovery key export, local administrator, ordinary user and optional network. Never log passphrases. Copy the verified offline closure, write boot entries last and verify by reading back.
5. Journal progress on persistent storage. Resume safely or offer recovery after interruption. Explain that formatting destroys previous data. Rollback of a system generation cannot recover erased partitions.
6. On first login offer settings migration, document import, backup destination, device tests and update policy. Include recovery media creation, restore drills, factory reset with confirmation and a repair console.

## 5. Desktop and original applications

Use an original Windows 7-inspired shell with a bottom taskbar, left launch menu, pinned and grouped applications, live previews, notification area, clock, show-desktop corner, glass-like borders, snap, minimize, maximize, Alt+Tab and keyboard navigation. Default to black surfaces with deep red highlights and a newly drawn Chinese dragon emblem. The emblem is a dragon that bites its tail around the crescent moon. Supply vector, small icon, monochrome, boot and high-contrast variants. Keep focus, warning and error states legible without color alone.

Bundle an offline rotating collection of cute anime-style female characters in the black, red and gold of the system. They are original characters, fully clothed, in the clean cel style of television anime, with the moon and occult line work as motifs. The owner wants real anime drawing, which code alone did not reach, so the pictures are made from the project's own descriptions and stored as data with their origin. Keep the colors quiet enough to work in front of them all day, and the left side dark for icons. Any outside artwork added later needs its source URL, creator, license, attribution, modifications and checksum. Offer dragon and plain backgrounds, a slideshow, per-monitor selection and user imports with fit, fill and tile.

Implement a compositor with damage tracking, frame scheduling, software fallback, window isolation, virtual desktops, scaling, rotation, refresh rate, color profiles, HDR capability detection and multi-monitor hotplug. Revert unconfirmed display changes after 15 seconds. Provide a font engine, Unicode shaping, bidirectional text, IMEs, localization, screen reader, magnifier, captions, sticky keys, contrast themes and reduced motion.

Build a shared first-party widget toolkit with menus, dialogs, drag-and-drop, printing, undo, clipboard, notifications, settings and accessibility trees. Applications must recover unsaved work after a crash, respect file permissions and support keyboard-only operation where applicable.

### Preinstalled application acceptance workflows

- **Browser** — implement URL handling, HTTP, HTML parsing, CSS layout, DOM, JavaScript, WebAssembly, canvas, media, storage, workers, downloads, tabs, bookmarks, history, private mode and developer tools. Isolate sites and renderers. Test forms, video calls, offline apps, international text and session recovery.
- **Virtual Machine Manager** — preinstall an original offline disk editor and VM manager. Create, inspect and clone fixed and dynamic VDI images. Configure CPU, memory, storage and boot media, install a guest from ISO, release captured input, pause, resume and cold boot. Build the hypervisor, virtual devices and guest firmware in this project. Keep disk editing available without virtualization support. Require [VM-01 through VM-06](requirements.md#preinstalled-virtual-machine-manager).
- **Calculator** — standard, scientific, programmer and conversion modes with decimal precision, history, copy and explicit domain errors. Compare against independent numeric fixtures.
- **Notepad** — plain text, encodings, line endings, large files, find/replace, autosave and conflict detection. Preserve untouched bytes and recover a draft after forced exit.
- **SCM** — implement Git-compatible objects, index, refs, packs, clone, fetch, branch, diff, merge, conflict resolution, commit, push and history through a GUI and CLI. Round-trip with an independent Git peer over HTTPS and SSH.
- **Music and video** — library, playlists, tags, seek, gapless playback, subtitles, streams and media keys. Implement WAV, FLAC, MP3, AAC, Opus, Vorbis and common video containers and codecs. Test corrupted files in isolated decoders.
- **Office** — word processor, spreadsheet and presentation editor with styles, tables, charts, formulas, recalculation, slide shows, spell checking, printing and PDF export. Round-trip ODF, OOXML and CSV. Warn before lossy saves. Disable untrusted macros by default.
- **Photos and documents** — thumbnails, zoom, rotate, metadata, slideshow, non-destructive edits and PDF viewing. Cover PNG, JPEG, GIF, WebP, AVIF, SVG, TIFF and camera formats with bounded decoding.
- **Explorer** — local and NAS browsing, address bar, search, previews, permissions, archive extraction, trash, restore, resumable copy, collision prompts and removable devices. Test disconnect during copy and full destination disks.
- **Terminal and shell** — PTYs, UTF-8, ANSI controls, tabs, scrollback, job control, scripts, pipelines, redirection, completion and history. Provide ls, pwd, cd, mkdir, rmdir, touch, cp, mv, rm, ln, stat, cat, less, head, tail, grep, find, sort, cut, awk, sed, xargs, tar, compression, chmod, chown, ps, top, kill, df, du, mount, umount, date, env, id, man, help, ip, ping, curl, ssh, ftp, sftp and package commands. Test exit codes and stream behavior.
- **Control panel** — users, credentials, privacy, updates, firewall, backups, themes, wallpaper, startup, default apps, devices, power, networking, display, sound and accessibility. Include per-app volume, input meters, mute, routing, sample rates, Bluetooth switching and microphone permissions.
- **Daily utilities** — mail, contacts, calendar, clock, screenshot and screen recording, camera, recorder, clipboard controls, task manager, disk utility, diagnostics, password vault, archive manager, remote desktop, backup and restore. Test import/export and offline behavior. Include an MS5P inbox and relay status panel.

## 6. Network and storage interoperability

Maintain a versioned registry of protocols, roles, required extensions, fixtures, independent peers and limitations. Expand it with each release. A generic claim of support for all modern protocols is insufficient.

- Link and routing include Ethernet, VLAN, Wi-Fi, Bluetooth, IPv4/IPv6 dual stack, ARP, neighbor discovery, DHCP, SLAAC, ICMP, multicast, routing, NAT, firewall, VPN, captive portal handling and mobile tethering.
- Transport and naming include TCP, UDP, QUIC, DNS, DNSSEC, encrypted DNS, mDNS, service discovery, NTP, TLS, certificate management and proxy configuration.
- Web and messaging include HTTP/1.1, HTTP/2, HTTP/3, HTTPS, WebSocket, WebRTC, SMTP submission, IMAP, CalDAV and CardDAV. Test proxy authentication, roaming, network loss and certificate errors.
- Remote access includes SSH, SCP, SFTP, FTP, FTPS, HTTPS, WebDAV and remote desktop. Keep servers off by default. Require explicit consent for plaintext FTP. Never silently fall back from protected transfers.
- NAS support includes SMB 2/3, NFSv4, iSCSI, discovery, encrypted credentials, Kerberos, persistent mounts, file locking, ACL mapping, quotas and reconnect. Test simultaneous writers, stale handles, sleep, Unicode paths and conflicting offline edits. Preserve both versions on conflict.
- Printing and scanning include IPP, network discovery, job cancellation and scanner acquisition. Provide a local diagnostic page distinguishing link, address, routing, DNS and application failures.
- Integrate [MS5P](MS5P.md) as a native socket family with a restricted routing service. It must remain usable without public DNS or a central server.

## 7. Safety and performance

Treat applications, translators, network input, peripherals, updates and removable files as untrusted. Use least privilege, separate service accounts, default-deny inbound filtering, per-app capabilities, secure boot, non-executable data, address randomization, stack protection, memory-safe implementation where possible and reviewed unsafe boundaries. Enforce local authentication, rate limits, disk encryption, automatic lock, recovery codes and user-controlled audit retention. Keep telemetry opt-in.

Use established algorithms and standardized wire formats. Require independent review, known-answer tests and interoperability evidence for every first-party cryptographic implementation before protecting real data. Block production release when assurance is missing. Maintain offline signing controls, key rotation, revocation, downgrade protection and an authenticated recovery path. Publish a vulnerability reporting process, patch policy, component inventory and end-of-support dates.

Measure startup, memory, latency, throughput, power and translated workloads against the same hardware and data sets. Profile before optimizing. Prioritize responsive input during I/O, bounded memory, asynchronous work, zero-copy paths where safe, batching and idle power reduction. Track software rendering separately. See [release gates](TESTING.md) for provisional budgets and evidence requirements.

## 8. Engineering requirements

These requirements apply from the first boot experiment through maintenance releases. Record decisions beside the affected component. A change may cite an existing decision when its assumptions still hold. Reopen it when workloads, platforms, dependencies or risks change.

### 8.1 Original implementation and language selection

Every executable part of the strict image must trace to project-authored source under the [source boundary](#source-boundary). This includes compiler-inserted helpers, language runtimes, standard library routines, generated bindings and startup code. Record generator inputs and inspect the emitted dependencies. Reject undeclared code even if it arrives through static linking. Share first-party implementations when their contracts match.

Select the language at the smallest independently testable component boundary where the choice makes a material difference. Document the problem before naming a language.

1. Specify required behavior, target architectures, privilege, available memory, worst tolerable delay, concurrency, portability and failure consequences.
2. Eliminate candidates that require an outside guest runtime, lack a viable target or cannot enforce the required safety and timing properties. Record why each was excluded.
3. Compare viable candidates on the same representative workload. Include memory safety, latency distribution, throughput, binary size, peak memory, energy, debugging, build reproducibility, readability and long-term toolchain availability. Rank criteria for this problem before measuring. Prototype competing options when the result is uncertain.
4. Include the cost of crossing language boundaries. Specify layout, ownership, lifetimes, calling convention, error translation and versioning. Never let an exception unwind across an incompatible boundary. Test both sides together.
5. Choose the best supported fit. When results are indistinguishable, prefer the simpler implementation with fewer toolchains. Record the evidence that would change the choice.

For example, CPU entry code may require a small assembly stub. Document its register and stack contract and move portable policy into a safer language. For a document parser, prioritize bounded memory and clear errors. For a compositor, measure missed frame deadlines under load. No example preselects a project-wide language.

### 8.2 Innovation for every problem

For each design problem, describe the simplest correct baseline, its limiting assumption and at least one original way to improve it. State a measurable prediction and a failure condition. Test the candidate and baseline with identical inputs, including a case unfavorable to the new idea. Record the result even when the baseline wins. Preserve standards compatibility, safety and human readability. Keep established cryptographic constructions and protocol requirements intact.

For example, when a NAS reconnects after a short outage, compare a full directory rescan with a bounded list of changed directories. Measure network bytes, memory and time to a correct view. Force a missing event and an expired change token. The optimized path must detect uncertainty and fall back to a full scan. Reject it if it silently loses an edit.

### 8.3 Performance, scalability and generality

- Define each input dimension and its expected range. For every material algorithm, give time and auxiliary space bounds for typical and worst cases. Explain assumptions about amortization, hashing, sorting, recursion, concurrency and I/O. Include copies, allocation counts, network round trips and lock contention when they dominate.
- Check the analysis against measurements at increasing sizes, including empty, ordinary, maximum supported and over-limit cases. Compare observed growth with the prediction. Explain discrepancies before approval. A benchmark alone cannot establish an asymptotic bound.
- For example, sorting n filenames with up to L characters using a comparison sort with O(n log n) worst-case comparisons can require O(L n log n) character work. Test long common prefixes. Account separately for directory reads, sort workspace and retained filenames.
- Set budgets for queues, memory, retries, recursion and parallel work. Define what happens at saturation and verify recovery after load falls. Report tail latency and fairness alongside throughput.
- Separate reusable behavior from machine, locale, device and application policy. Test shared interfaces with distinct consumers. Avoid speculative extension points and one-off assumptions about path lengths, page sizes, byte order, screen size or network availability.

### 8.4 Clean and traceable code

- **Structure and names.** Organize files by responsibility. Keep a component entry point, its public contract and its tests easy to locate. Name directories and files for the behavior they own. Use domain nouns for values, verbs for actions and predicates for booleans. Include units where ambiguity matters. Prefer retry_delay_ms and flush_pending_writes over value and process. Follow the chosen language’s ordinary syntax and casing.
- **Formatting and syntax.** Pin a formatter and diagnostic settings per language. Require a clean formatting check, successful parsing and compilation, and no unexplained warnings. Prefer direct expressions and explicit control flow. Avoid clever syntax that hides allocation, mutation, blocking or early exits.
- **Duplication and dead code.** Remove unused imports, variables, methods, flags, dependencies, unreachable branches and obsolete alternatives. Review repeated logic for a shared invariant. Consolidate it where the behavior must evolve together. Check platform-specific builds before declaring a path dead. Keep intentional independent test oracles separate.
- **Call paths.** Give each workflow a visible coordinator. Remove pass-through methods, circular dependencies and chains of callbacks that obscure ownership. At each cross-file hop, identify the decision, transformation or isolation boundary it provides. Document asynchronous handoffs, cancellation, lock ownership and the path back to the caller. Require a termination condition for recursion and retries.
- **Debugging.** A reviewer must be able to start at a user action, locate the state change, follow a failure to the displayed error and identify the corresponding test. Use stable operation identifiers across processes without logging sensitive content. If the reviewer cannot reconstruct the path, simplify it before merging.

### 8.5 Errors, defects and risk

Define success, partial success, failure and cancellation for every fallible interface. Handle errors where recovery is possible. Otherwise propagate them with context and preserve the original cause. Never swallow exceptions, silently discard failed writes or report success before the promised durability point. Release resources on every exit. Retry only when safe, with a deadline and attempt limit.

Test interrupted operations, invalid inputs, resource exhaustion, concurrency and cleanup. For each bug, preserve the smallest reproducing case and demonstrate the regression test failing before the fix and passing afterward. Review privilege, input trust, memory ownership, sensitive data and possible consequences of misuse. Record how the design prevents or contains exploitation and how a faulty update can be withdrawn.

Classify the highest credible harm for every change. Record likelihood and uncertainty separately, including who is exposed, what can be lost, how far failure spreads, how it is detected and whether recovery is possible.

- **Low** covers localized, reversible effects such as a cosmetic defect. Require a focused check and normal review.
- **Moderate** covers a recoverable workflow interruption or degraded service. Add failure and recovery tests.
- **High** covers possible data loss, unauthorized access or system-wide failure. Require independent review, isolation evidence and a rehearsed recovery procedure.
- **Critical** covers plausible irreversible widespread harm or compromise of the boot or update trust chain. Require independent specialist review and verified containment before enabling the change.

Record initial risk, mitigations, residual risk, reviewer and open questions. Escalate uncertain high-impact changes for review. Unresolved high or critical defects block release. A high-impact component retains its review obligations even after its tests pass.

### 8.6 Human understanding and a 20-year maintenance horizon

Write documentation in layers. A beginner should find a plain-language purpose and worked example. A novice should be able to build it, run a test and trace a normal operation. A mid-level developer should be able to change behavior and diagnose failure. A senior reviewer should find invariants, tradeoffs, complexity, compatibility and recovery assumptions. Explain why constraints exist beside the relevant code.

For each new component or major redesign, ask a reviewer unfamiliar with it to explain one success and one failure to another person using the repository alone. Record confusing names, missing steps and unnecessary indirection. Fix them and repeat the walkthrough. Include reviewers of different experience levels in milestone usability checks.

Plan for at least 20 years of change. Version persistent formats, wire protocols and public interfaces. Specify integer widths, units, encoding, endianness, time ranges and unknown-field behavior. Preserve old fixtures, migration tools, build instructions and source provenance. Test upgrade from the oldest supported version, interrupted migration, restoration and export to a documented format. Give users a recovery path before retiring a reader or toolchain. Reassess assumptions at each major release and at least annually.

### 8.7 Required review record

Include the following in each change review, linking reusable component records where applicable. Explain any inapplicable item. Missing evidence keeps the relevant gate open.

1. What problem does this solve, for whom, and how can another developer reproduce it?
2. Where did the code come from, why is this language the best fit, and what alternatives were measured or excluded?
3. What original improvement was explored, what failed, and what evidence selected the final approach?
4. What are the time, space and scaling limits, and what happens beyond them?
5. Can a reader trace a successful operation and a failed one? Which names, files or calls were simplified?
6. Which automated checks, regression cases and human reviews passed? What remains untested?
7. What can go wrong, what risk remains, and how will users recover now and after future migrations?
