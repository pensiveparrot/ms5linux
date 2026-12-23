# Limitations and remediation plan

Every item is open. This plan describes proposed work and the evidence needed to close it. The milestone names come from [the verification plan](TESTING.md). Closing an item applies only to the exact release and environment tested.

## R01 · Upstream Nix and original code

**Decided on 23 December 2026: no external libraries, except for package management.** The guest may ship upstream Nix. Everything else stays first-party. No package manager exists in the guest yet, so today's images contain no outside code at all.

- Port a pinned Nix release. List every transitive runtime dependency, version, source and reason for inclusion.
- Confine that code to the package manager. It runs as an ordinary user program. No other component links, loads or calls it.
- Keep the base image complete without it. The strict build, its tests and recovery must pass with the package manager absent.
- Keep the desktop software center independent of the backend, so an independent implementation can replace it. Test installation, removal and rollback through the same user workflows.

**M0 evidence.** Inventory host tools separately from guest files. Trace generated code, archive members, compiler helpers, dynamic imports and boot components to source. Demonstrate that an intentionally added unapproved library blocks the strict build, including when statically linked.

**M2 evidence.** Compare a pinned reference and guest using identical fixtures for lazy evaluation, missing inputs, derivations, store paths, archive round trips, offline imports, interrupted profile switches and garbage collection. Record unsupported expressions. Compare platform-dependent results against explicitly documented expectations. Never count a skipped operation as compatible.

## R02 · Qualify the experimental boot image

[Prototype evidence](BOOT.md) covers only one host with a built-in shell and four child slots for diagnostic workers or catalog applications. The first release deliverable is a developer disk for a disposable VM. It depends on the M0 build inventory. It can proceed while R01 is open because it needs no guest package manager.

1. Build an EFI loader and kernel that report boot stages to serial. Stop with a visible diagnostic on a missing kernel or unavailable root device.
2. Add user mode, a shell, a writable disk filesystem and flush support. Distinguish a RAM filesystem from the mounted disk in shell output.
3. Create a standalone VDI. Copy it to another host without the build directory, parent snapshots, installer ISO or shared folders.
4. Follow the [VirtualBox settings](TESTING.md#future-virtualbox-quick-start). Write a unique marker to disk, flush, shut down, discard VM memory state and start a fresh VM using the same disk. Verify the exact bytes. Boot an untouched copy as a negative control and confirm the marker is absent.

**M1 evidence.** Publish the disk digest, build revision, VM configuration, both serial transcripts and control result. A successful resume from saved memory does not qualify. Label the disk experimental and list unavailable features. The ISO and installation checks begin at M2.

## R03 · Installation and rollback can lose data

Use disposable disk fixtures for blank, occupied, encrypted, nearly full and ambiguous targets. Attach a second disk containing known files. Swap device order between discovery and confirmation. The installer must stop if it cannot establish that the selected target is unchanged.

At each write boundary interrupt the VM, reconnect the same disks and boot recovery. Record whether the operation resumes, returns to the last usable generation or needs backup restoration. Test data migrations separately from system rollback. Disable resizing and side-by-side installation for layouts without recovery evidence.

**M2 evidence.** Compare the untouched disk byte for byte, boot the recovered installation, restore user files to a clean disk and verify their contents. Repeat from the downloaded ISO. Keep destructive paths unavailable for unqualified layouts.

## R04 · Daily use depends on hardware and applications

Qualify one specific combination at a time. Track CPU, device IDs, firmware, driver revision, host or guest architecture, application version and workload. Carry forward failures even when a newer release passes.

- **Hardware.** Start with virtual devices, then one documented physical desktop and laptop. Exercise cold boot, external displays, audio switching, network recovery, sleep and battery operation. Show missing drivers before installation. Offer a live trial when the hardware is unknown.
- **Foreign programs.** Two steps done: samples for all three formats run, and Linux programs have child processes, threads, signals, pipes and the shared libraries of a distribution, so the unchanged Bash, Python, SQLite, Lua, BusyBox, jq, ripgrep and the Go programs yq and fzf work, see [the design](design.md#programs-of-other-systems). Sockets, graphics, and the libraries that Windows and macOS programs expect are open. Start with a small independently written fixture for each executable format. Progress to a real application and a saved document. Record whether failure occurred in loading, syscall handling, runtime libraries, graphics, translation or a required external service. Reproduce that operation in a focused regression test. Keep vendor-dependent features blocked until available through authorized interfaces.
- **Built-in applications.** Begin with a shared text and file workflow. Create a multilingual document in the editor, find it in Explorer, move it to a NAS, reopen it in the office suite and print it. Extend the same test with a disconnected share and conflicting edits. Preserve both revisions. Repeat for each [application workflow](SPEC.md#preinstalled-application-acceptance-workflows).
- **Artwork.** Icons and the drawn backgrounds are first-party code. The three anime characters, the dragon, the moon and the emblem are original pictures, made for this project with an image model from the descriptions in `desktop/art/README.md`, which also records model and date. Outside artwork added later must have a recorded source, author, redistribution terms, attribution and digest.

**M3 through M6 evidence.** Publish per-workflow results, comparison files, timing data and known gaps. A software rendering fallback can qualify for basic display while accelerated graphics remains open. An alternative native app can help a user finish a task but cannot establish foreign binary compatibility.

## R05 · MS5P cannot create a missing physical link

Separate the availability of a local service from the reachability of a remote recipient. Provide distinct indicators for local connectivity, reachable peer, queued message, relay custody and recipient confirmation. Show the last successful contact and message expiry. Never trigger a paid call without consent.

Before interoperability testing, finish the [wire draft](MS5P.md#draft-framing). Define exact payload layouts, size accounting, version selection, error behavior and receipt semantics. Publish shared examples with expected bytes. Qualify how actual links advertise a smaller outbound payload limit before relay custody.

**Host simulation.** Run the [three-node outage drill](MS5P.md#three-node-outage-drill) for a JSON record of the first four scenarios below. The relay and recipient ingest serial records in child processes that exit without cleanup. Recovery checks include partial reception, committed custody and inbox deduplication. Physical reboot and power loss remain untested. The [single-frame and fragmented custody tests](TESTING.md#ms5p-offline-custody-checks) exercise the disconnected queue, relay restart, lost receipt and expiry cases below with synthetic events. The [relay limit](MS5P.md#relay-payload-limit) rejects oversized third-party fragments before custody and pauses incompatible queued traffic. The [delivery report](MS5P.md#delivery-status-snapshot) separates the local offline switch, fragment progress, expiry, relay custody and recipient confirmation. The [route preview](MS5P.md#preview-a-simulated-route) distinguishes advertised paths from permitted paths and local readiness. An optional [peer snapshot](MS5P.md#preview-a-resumed-transfer) identifies a missing fragment before reserving a retry. Live connectivity and last successful link contact still require a link adapter. The [route tests](TESTING.md#ms5p-route-checks) also simulate a three-hop path, unavailable phone service and isolated cable. The service, authenticated links and carrier tests remain open.

**M4 evidence.** Use three nodes A, B and C with public Internet and DNS disabled.

1. Disconnect every link. A queues a message and shows no delivery confirmation.
2. Connect A to B only. After durable custody, restart B, disconnect A and confirm that B retained the message.
3. Connect B to C. Drop the first receipt and retry. C must display one copy. Reconnect A to B and verify that A reports delivery only after receiving the recipient receipt.
4. Repeat with a message that expires before B reaches C. Confirm that it never arrives. Repeat with unavailable phone service and an isolated cable modem. Both must report the missing path.
5. Record independent results for a line simulator, an authorized live phone circuit and an authorized cable network. Never generalize a simulated result to a live carrier.

## R06 · Security, performance and universal proof

Keep early builds isolated from personal files, credentials and production networks. Track each protocol by version, client or server role and tested peer. Keep unverified services disabled. Require the [security review](SPEC.md#7-safety-and-performance) before trusting a first-party implementation with sensitive data.

For performance, compare the same workload and hardware across revisions. Record startup, idle memory, interaction latency and power separately. If an optimization regresses correctness, revert it and keep the benchmark as a regression case.

**M6 evidence.** Freeze the mandatory test inventory before running a candidate. Report passed cases divided by all mandatory cases, including unavailable and skipped cases in the denominator. For example, 98 passes and two unrun cases give 98% coverage of the required passes. Publish gaps alongside results. Never remove a failing case to improve the percentage.

## Closure record

For each item, add a record to the release report with the following fields. Reopen the affected scope when a dependency, interface or machine profile changes until its tests pass again.

- Remediation ID, milestone and responsible component
- Requirement, decision and any approved exception
- Source revision, artifact digest and exact environment
- Test IDs, expected behavior, observations and evidence links
- Remaining exclusions, user-visible fallback and next verification step
- Reviewer, date and outcome of open, verified for scope, or blocked

A documented exception leaves the original requirement unmet. An empty record means no evidence.
