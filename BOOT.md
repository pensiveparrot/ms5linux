# Experimental x86-64 boot prototype

Use only disposable VirtualBox guests. Never attach physical drives or personal data. One built-in ring-3 shell controls the entire test volume and can halt the VM. Four child slots run diagnostic workers or programs from the disk catalog of five built-ins and up to eight extensions. There is no authentication or support for untrusted programs.

## Reproduce on Windows

Before building, shut down the VM and preserve any working disk outside the build directory. The builder replaces its output. This version changes the storage and program partition layout. See [migration](#migration-from-ms5fs001) for older disks.

Run from the repository root with Python 3.13.17, rustc 1.100.1 for x86_64-pc-windows-gnu, its bundled LLD 23.1.5 and VirtualBox 7.2.24r175303. The builder looks under the default rustup toolchains directory. Set RUST_TOOLCHAIN to the toolchain directory to override it.

~~~powershell
python tools/build.py
python tools/test_build.py
python tools/test_vdi.py
python tools/test_machine.py
python tools/test_volume.py
python tools/test_desktop.py
python tools/test_picture.py
python tools/test_deploy.py
python tools/desktop_smoke.py
python tools/folder_smoke.py
python tools/programs_smoke.py
python tools/smoke.py
python tools/power_test.py
python tools/machine_smoke.py
python tools/live_smoke.py
python tools/install_smoke.py
python tools/rescue_smoke.py
~~~

`python tools/run_suites.py` runs the `*_smoke.py` commands above and then `power_test.py`, several at a time where memory allows, in about 20 minutes. It skips suites that already passed on the current build. To repeat one group, use for example `python tools/smoke.py files` or `python tools/install_smoke.py lost`. Run `power_test.py` last because it rebuilds shared files.

After all seventeen commands pass on a clean checkout, run `python tools/evidence.py` to package local evidence. It runs the [pinned clean rebuild](#pinned-clean-rebuild), includes tools/build-lock.json and build/reproduction.json, checks build hashes, rejects missing or stale captures and cross-checks the random volume and profile markers. It builds an echo VDI from the same EFI and writes build/ms5linux-experimental-REV.zip with the revision, both VDIs, live, installer and recovery ISOs, the installation plan, manifests, logs, screenshots and SHA-256 inventory. REV is the first seven characters of HEAD. Existing archives are preserved. The packager does not rerun the tests, sign the output or upload files.

The builder replaces build/ms5linux-x86_64.vdi, build/ms5linux-x86_64.iso, build/ms5linux-installer-x86_64.iso and build/ms5linux-recovery-x86_64.iso. Keep the generated media pristine. The runner makes verified disposable clones with unique media IDs (fixed for control and local, dynamic for persistence), registers fresh headless machines, captures display and serial evidence, powers off and removes its fixtures. Each VM uses EFI64, two CPUs, 1024 or 2048 MiB RAM (4096 MiB for the two display modes), VMSVGA with 128 MiB, SATA port zero for hard disks, SATA port one for optical media and no NIC. At the prompt, type in the VirtualBox window with the virtual PS/2 keyboard. COM1 at 115200 8N1 is optional. Both inputs feed the same shell. Type `help` for the commands. Halt stops the CPU and leaves power control to VirtualBox. Shutdown requests ACPI S5 after a SATA flush on the persistent guest. The live guest discards RAM files.

The loader checks the VirtualBox RSDP, RSDT, FADT and DSDT checksums while firmware mappings are active. It accepts the static VirtualBox S5 package and a single 16-bit PM1a control register at 0xb004 or 0x4004. Only 0xb004 was exercised here. Discovery trusts firmware addresses and does not interpret general AML. Unsupported profiles report an error and return to the prompt. A flush failure halts without requesting power-off.

## Graphical desktop

The live ISO starts the desktop by itself. On a persistent guest type `desktop` or press F7 at an empty prompt. `console` in the Terminal window, or **Text console** in the launch menu, returns to full-screen text. Files, plans and the shell session stay the same in both.

- **Launch menu.** Press Super (the Windows key), Ctrl+Esc or the dragon button. Type to search, use Up and Down, then Enter.
- **Windows.** Drag titles to move. Drag to the left, right or top edge to snap. Double-click a title to maximize. Drag any edge to resize. Super with the arrow keys snaps, maximizes and restores. Alt+Tab switches, Alt+F4 closes and Super+D shows the desktop. Hover over a taskbar button for a preview.
- **Files.** Browse [folders](#folders-and-files) with a path bar, history buttons and a details pane that previews text. Select several items with Ctrl, Shift or Ctrl+A. Drag them onto a folder, a place on the left or the trash, and hold Ctrl to copy. Right-click for the menu. Ctrl+X, Ctrl+C and Ctrl+V move and copy, Ctrl+Shift+N makes a folder, F2 renames, Delete moves to the trash and Ctrl+Z takes the last change back. Ctrl+F searches names and the contents of text files below the current folder. Down goes to the results and Esc clears the search. When a name is taken you choose to keep both, replace, skip or cancel. **System** holds the 32 settings files and **Earlier versions** restores what their last change replaced.
- **Notepad.** Edit text files of up to 4 MB with find, replace, undo and a choice of fixed or proportional letters. Windows line endings and byte order marks stay as they were. Notepad keeps a draft of unsaved text every few seconds and offers it after a crash. It asks before it replaces a file that changed in the meantime, and it refuses to open files that are not text.
- **Terminal.** The ordinary ms5linux shell, and a terminal for the programs that it starts: they color their text, draw frames and take the whole window. Resizing the window changes its grid, wraps longer lines and tells the programs. The last 1024 lines that leave the top are kept, and the wheel, the bar at the right edge and Shift with Page Up or Page Down show them. Ctrl+C stops the program in front and Ctrl+Z pauses it. Ctrl+V pastes the first line of the clipboard. `open NAME` shows a file or folder in its window. Type `probe-desktop` to crash the desktop on purpose and check that the text console returns.
- **Virtual Machines.** Create, edit and delete the same MS5VM001 plans as `vm`. Names, limits and disk estimates follow the shell. **Start** stays disabled because this build cannot run guests.
- **Calculator.** Standard mode computes in decimal with 32 significant digits and shows 16, so 0.1 + 0.2 is 0.3. Programmer mode works on 64-bit values in four bases and wraps on overflow.
- **Settings.** 100 to 200 percent interface size, seven backgrounds with previews or a new character every hour, high contrast, pointer speed, swapped buttons and the keyboard layout. **Save settings** writes one file, `desktop.cfg`. Changes otherwise last until the desktop closes. Sizes that would not fit the display are not offered, and windows return to their place when you go back to an earlier size. **Storage** shows the space under /home and compares every file with its checksum.
- **Task Manager.** Processor and memory history, every program with its memory and whether it works, waits or is paused, task slots and interrupt counts. **End task** stops the selected program. Ctrl+Shift+Esc opens it.

Under VirtualBox the pointer follows the host without being captured. This uses the hypervisor's guest device for positions only. The mouse falls back to captured PS/2 motion elsewhere, and everything works without a mouse. F1, F3 and F4 still select US, Greek and Korean input. Use Alt+F2 for a hexadecimal scalar inside the desktop because F2 renames.

The desktop needs about 52 MiB at 1280 by 800 and 68 MiB at 1920 by 1080, of which 28 MiB hold documents. It works from 640 by 480 up. If memory is short it reports an error and the console stays.

Limits: one user without login, one window per application, no sound, screen reader, printing, network or user-supplied wallpaper. Desktop text covers ASCII, Latin-1, Greek and Hangul. Everything shares one process, so a crash closes all windows. Notepad's draft can miss the last few seconds of typing.

## Folders and files

Your files live under `/home`, on the live ISO in memory and on an installed disk in its own partition. The shell starts there and shows the current folder in front of its prompt, with `~` for `/home`.

~~~text
mkdir -p Work/2027
cd Work/2027
write "first note.txt" Rent 900
append "first note.txt" Food 300
cat "first note.txt" | sort > sorted.txt
cp *.txt ~/Documents
cd
tree Work
find rent
trash Work
trash
~~~

- **Names** take up to 255 bytes of printable UTF-8 and distinguish case. Put names with spaces in quotes or write a backslash before each space. Tab completes names. `*` and `?` match any names except hidden ones, which start with a dot.
- **Folder commands** are `cd`, `pwd`, `ls [-l] [-a]`, `tree`, `mkdir [-p]`, `rmdir`, `touch`, `cp [-f]`, `mv [-f]`, `rm [-r]`, `find [FOLDER] TEXT`, `stat`, `du`, `df`, `check` and `open`. `cp` and `mv` refuse to replace a file without `-f`.
- **Text** goes through the same filters as before, now over any number of rows up to 4 MiB in total. `wc FILE` counts lines, words and bytes. `cat` prints 500 rows and tells you how many follow.
- **Trash.** `trash NAME` moves an item to `/home/.trash` with its old place. `trash` lists items with a number, `trash restore NUMBER` puts one back and `trash empty` deletes them for good. `rm` skips the trash.
- **Checks.** `check` reads every file and names the first damaged one. `df` shows free space, the number of saved changes and whether the volume had to be repaired at startup.

The top folder `/` holds the 32 settings files of up to 240 bytes from earlier builds, among them `desktop.cfg` and the virtual machine plans. Type `cd /` to use the commands in the sections below on them, or name one with a leading slash, as in `cat /desktop.cfg`. `/.previous` shows them before their last change. Settings files and files under `/home` copy into each other.

Every change is on the disk completely or not at all. That includes moving a folder, replacing a file and emptying a folder of thousands of items. After an interruption the volume shows the state before or after the change. If the newest state is damaged, it goes back one change. The shell then warns at startup that the last change may be missing, the desktop says so too, and `df` shows `restored` until the next start.

**Read a disk on the host.** Power off the machine first. These commands never write to the disk.

~~~powershell
python tools/home.py working.vdi list
python tools/home.py working.vdi check
python tools/home.py working.vdi get "Documents/first note.txt" note.txt
~~~

Limits: no owners, permissions, links, quotas, encryption or older versions of files under `/home`. Paths take up to 512 bytes and 32 levels. A volume grows with its partition up to 64 GiB and needs at least 4 MiB. A large copy keeps the rest of the system waiting. The checksums find accidental damage but not deliberate changes. Disks made before this version have no home partition. Their shell starts at `/` and everything there works as before. To move, [restore their settings files to a new disk](#offline-file-recovery).

## Pinned clean rebuild

Use the Windows x86-64 tools listed above. The normal developer build records versions. The reproduction command and evidence packager additionally require the versions and binary hashes in tools/build-lock.json. Run from the repository root. Choose a new report filename for each run.

~~~powershell
python tools/reproduce.py --local --output build/reference.json
~~~

The verifier copies the Rust sources from boot, user and desktop (without its host test harness), the three pictures in desktop/art, protocol/ms5p/lib.rs, the first files of /home from seed, tools/build.py, tools/home.py, tools/live_iso.py and tools/vdi.py into an empty temporary directory. It normalizes CRLF to LF in the copies of text files, runs the ordinary image builder with Python site packages disabled and repeats the static archive rejection test. It hashes the files independently and checks the exact manifest inventory. The current report covers 101 source files and 24 generated outputs, including the application catalog, desktop image, first home volume, user binaries, four EFI object and executable pairs, installer plan, recovery GPT, live program data, three ISOs and persistent VDI. The temporary images are discarded. The working media stay untouched.

The format 3 report includes a `links` inventory for the persistent, live, installer and recovery EFI executables, the desktop, the shell and five built-in programs. Regenerate format 1 and 2 references before comparison. The verifier relinks each clean object alone in an empty directory using the pinned LLD with default libraries disabled. It requires identical executable bytes and a matching link map. It checks public and static symbols for the expected object and entry point, allowing the linker-defined image base. It also repacks each user executable and compares it to the corresponding program binary.

The `dependencies` section uses the same eleven executable paths. For each entry the verifier independently recompiles the Rust crate with dependency output enabled. The object must match the one used for linking byte for byte. The two compiler dependency lists must agree. The report records the crate root, configuration flags and sorted relative file paths. Look up each Rust path in `inputs` and each embedded artifact in `outputs` for its SHA-256 digest.

All four EFI variants include the shell and program index. The installer also embeds the installation plan. Persistent and live embed the desktop. Live and recovery embed the program bundle. Live adds the first home volume and recovery the reference GPT. The verifier rejects missing or unexpected embedded files for each variant. For example, `build/ms5p.exe` lists `protocol/ms5p/lib.rs` alongside three user sources. The optional echo example is copied into the clean source tree but does not participate in the standard links.

This inventory follows rustc's reported file inputs for the current paths without spaces inside the source tree. It excludes compiler internals and implicit host dependencies. It cannot establish authorship or replace the source review in R01.

Each link entry identifies the expected object and entry point and records SHA-256 hashes for the object, linked image and normalized map. Map comparison normalizes line endings and removes the local time rendering of the zero timestamp. The evidence ZIP includes these eleven normalized maps for inspection. This check cannot attribute code already present inside a compiler-produced object. Optional extensions and power-loss diagnostics remain outside the inventory.

With `--local`, the verifier also checks the original source bytes and existing build outputs against build/manifest.json and compares all generated hashes to the clean rebuild. Keep the original objects, executables and maps in place for this check. Without that flag it works in a fresh checkout with no build directory. For a second host, check out the same revision, copy only the reference report from the first host and run the following command.

~~~powershell
python tools/reproduce.py --compare reference.json --output second.json
~~~

A mismatch reports the affected section and keys and exits unsuccessfully. A reference supplies comparison data only. It cannot choose programs or file paths for the build. Keep both reports with the revision and host records. Two runs on the same machine test repeatability only.

The lock covers the Python executable and runtime DLL, rustc, its adjacent DLLs, Rust core library and metadata, and bundled LLD. It excludes the OS, Python standard library, other system dependencies, Nix and VirtualBox. Recheck the tool origins and review the hash changes before accepting a toolchain update. These unsigned reports do not authenticate a build host.

## Package a live playtest

From the project root on the configured build host, run the following commands in order.

~~~text
python tools/build.py
python tools/deploy.py
~~~

The second command prints the folder under `deploy/` named for the first 12 characters of the ISO SHA-256. It checks its inputs against the build manifest and reconstructs the ISO from the live EFI before publishing. It refuses to replace an existing playtest. Keep the whole folder together and use a writable location for VirtualBox settings. The generated files are local build outputs.

The folder holds two machines. `ms5linux-live-HASH.vbox` boots the ISO and forgets everything at shutdown. `with-disk\ms5linux-disk-HASH.vbox` runs the same system installed on a dynamic 64 GiB disk, whose file starts at a few megabytes. It opens the desktop at startup and keeps your files. The packager writes the layout that the [installer](#experimental-installer-iso) produces and turns on **Start with the desktop**.

Open either `.vbox` file with VirtualBox Manager and choose **Start**. On subsequent runs select the registered machine. VirtualBox may update its settings and create logs and EFI variables beside the profile. The ISO or disk is the only attached medium. There is no host networking or COM1 connection. The guests use two virtual CPUs, 2048 MiB RAM, a 1280 by 800 display and VMSVGA with 128 MiB of video memory.

Before you register a new folder, `python tools/deploy_smoke.py deploy/ms5linux-live-HASH` can boot a copy of it. It uses the packaged profiles, compares the screen with the desktop on this computer, saves a note on the disk, cuts the power and looks for the note again. The folder itself stays untouched.

The [desktop](#graphical-desktop) opens after a few seconds. Follow `PLAYTEST.txt` for a short tour. To try the text console, choose **Text console** in the launch menu. At an empty prompt, press **F5** (serial Ctrl-G) to preview a quick menu command. Move between columns with Left or Right and between rows with Up or Down. Home and End jump to the first and last entries. Enter runs the selection. Press F5 again, Esc on the keyboard or Ctrl-G over serial to cancel. You can also enter a single digit directly. Try `1` to list programs, `2` for a calculation and `7` or `8` to enlarge or restore text. Type `menu` to reopen the list, `desktop` to return to the windows and `shutdown` to finish. Files in the live shell disappear at power-off. If you need to create a VM manually, follow the live ISO instructions below using the packaged ISO. The SHA-256 in `SHA256SUMS` checks the ISO bytes. This is an unsigned experimental build.

## Live ISO

To try the shell without a hard disk, create a disposable x86-64 VirtualBox VM using the EFI64 settings above. Skip unattended installation. Add build/ms5linux-x86_64.iso as a DVD on SATA port 1 and select optical boot. Leave the hard disk slot empty. The [desktop](#graphical-desktop) opens with a LIVE RAM badge in the taskbar. The ISO has no installer, disk selector, partitioner or recovery tools. Open Terminal to run these commands.

~~~text
pwd
write note hello from RAM
cat note
wc note
calc 6 * 7
shutdown
~~~

The shell reports saved in RAM only. Expect three words, 14 bytes and the answer 42. After a new boot, cat note reports an absent file. A shell task restart within a session preserves RAM files. Use a disposable copy of the VDI instead for persistent work.

The builder compiles a second EFI executable from the same sources with the live configuration. boot/disk.rs shares the program catalog, entry checks and CRC validation across builds. boot/live.rs reads five embedded MS5APP02 records. The live configuration excludes boot/ahci.rs at compile time. boot/fs.rs initializes one empty snapshot of settings files in memory. boot/live.rs keeps the home volume in page frames, up to a quarter of the RAM and 1 GiB, and leaves 64 MiB for everything else. The guest does not access the optical drive after firmware handoff or scan for hard disks. There is no automatic fallback between storage modes.

tools/live_iso.py writes ISO 9660 descriptors and an El Torito UEFI no-emulation catalog. Firmware reads the EFI/BOOT/BOOTX64.EFI fallback path inside an 8 MiB FAT12 image. Fixed metadata and a single directory tree make the image repeatable. The builder rejects empty payloads and executables exceeding the available clusters. Only VirtualBox EFI64 on one Windows host has been exercised. Legacy BIOS, physical optical drives, USB boot and Secure Boot remain unqualified.

## Experimental installer ISO

Only use fresh disposable VirtualBox disks on the tested EFI64 profile. This installer writes partitions. Do not attach personal data, shared disks or physical drives. For a session without disk writes, use the separate live ISO above.

1. Build the media. From the repository root run the following command once for each new test target. The helper requires the matching build manifest, plan and installer ISO. It refuses existing paths and prints a random 16-character target ID.

~~~powershell
python tools/prepare_target.py build/test-target.vdi
~~~

2. Create a disposable EFI64 VM with two vCPUs, 4096 MiB RAM and no network. Attach test-target.vdi at SATA port zero and ms5linux-installer-x86_64.iso as the DVD at SATA port one. Select DVD boot and skip unattended installation.
3. Compare the displayed ID with the helper output. To cancel press Esc. To proceed type uppercase ERASE, a space and the exact ID, then Enter. Any mismatch cancels immediately. Confirmation uses the firmware keyboard or COM1. There is no default selection for unmarked disks.
4. Wait for the installation verified message. Power off the VM, disconnect the ISO and boot from the installed VDI. Write a file, run shutdown and start the VM again. Verify the file with cat. The installed guest starts with the shell. Type `desktop` for the graphical desktop. There is no login.

The first-party installer uses UEFI Block I/O before exiting firmware. The helper creates a new dynamic 64 GiB VDI with a preparation record in sector zero. It binds the target to this build's sector plan using CRC32. Firmware requires one matching non-removable writable whole disk with 512-byte sectors. The installer compares the handle, protocol address, media ID and preparation ID after confirmation, then checks planned sectors again. Only zero sectors and exact matches can precede a write outside the preparation sector. This is an opt-in test fixture. The marker and CRC provide no authentication and the installer does not scan every unallocated sector, detect encryption or support arbitrary disks.

Before asking for confirmation, the installer displays two counts for nonzero plan sectors outside the protective MBR. `Already matched` counts sectors identical to this build. `Still to write` counts empty sectors that need data. The numbers correspond to `matched_nonzero` and `missing_nonzero` in [offline inspection](#inspect-an-interrupted-installation). A fresh prepared target should show zero matches. On resume, even when no payload sectors remain, the installer must still replace the preparation marker with the MBR.

The installer remembers exactly which planned sectors need writing. If this set changes during confirmation, it stops with `STOP target changed` before starting the write pass, even if the totals stayed equal. The write pass moves up to 64 neighboring sectors per firmware call. It rechecks a whole batch before changing any of it, writes only the missing sectors and reads them back. The backup GPT, primary GPT and MBR are still written alone, last and in that order. A failure during that pass can leave a partial installation. Preserve the disk and inspect it offline.

The plan installs a 96 MiB FAT32 EFI partition, a 17 KiB MS5FS002 volume for settings files, 42.5 KiB of application records and a [home volume](#home-volume-ms5fs003) on the remaining 63.9 GiB. The installer writes only its first blocks. The kernel fills the partition when it mounts the volume. The kernel and applications come from the persistent build. A sparse plan stores one 64-bit LBA and 512 data bytes per record, including explicit zeros for both GPT tables, file data and the root. Each changed sector is read back. The installer flushes the payload, backup GPT header and primary GPT header separately. It then rereads every planned sector except the marker and requires an exact match, including planned zeros. It rechecks the entire marker before replacing it with the protective MBR and flushing the completed disk.

If interrupted during installation, keep the original disk and matching media together. The same installer can resume after renewed confirmation when the marker is intact and all planned sectors are empty or match. Never recreate a marker on a used disk. Stop on any conflict and preserve the image for inspection. After the final MBR flush, remove the DVD and boot the installed disk. If the marker is missing and the disk does not boot, preserve it for inspection. Torn sectors, volatile drive caches and physical power loss remain unqualified. No general journal, package rollback, resizing or account provisioning is provided.

### Inspect an interrupted installation

Shut down the VM and release the VDI. Use the original build directory and matching ISO. The following command opens a standalone 64 GiB VDI under a read-only lock and compares only the sectors in the verified installation plan.

~~~powershell
python tools/prepare_target.py --inspect build/target.vdi
~~~

- `prepared` means the marker matches and the remaining planned sectors are empty. `resumable` means some or all of the nonzero payload and partition records already match. For either state, check the target ID against your records before booting the matching installer and confirming again.
- `blocked` means the marker is missing or invalid, the plan differs or sectors contain conflicting data. Preserve the disk. The report includes the reason and, for data conflicts, the logical block addresses in `conflict_lbas`.
- `published` means the protective MBR and all other planned sectors match. Remove the installer before booting. `published-changed` means the MBR matches but planned sectors differ. Normal file writes can cause this. Preserve the disk and use a clone for recovery.

The report excludes sector zero from the nonzero counts. It cannot establish ownership, detect unrelated data outside the plan or guarantee bootability. It never repairs a disk.

The host block I/O model in tools/check_install.rs links the installer with simulated firmware callbacks. It injects five failure modes at each of 225 sector writes and four flushes. It models a missing or persisted write, loss of all or alternating unflushed sectors, and a partial prefix write. Each of the 225 writes has a boundary that leaves a sector different from both the old and new contents. The installer must reject these conflicts before confirmation. Other outcomes require a successful retry or an already complete disk with no preparation marker. Physical cache behavior and arbitrary byte corruption remain unqualified.

Run `python tools/install_smoke.py sectors` after building to interrupt six individual writes on one disposable target. The other parts of the suite are `refusals`, `checkpoints` and `lost`. Without a name all four run, three at a time. The diagnostic installer stops after firmware accepts each selected sector, before readback and the first explicit flush. VirtualBox powers off the guest. The harness checks the exact prefix of the installation plan, including the original preparation marker, and hashes the attached control disk after every boot. Each restart requires the same target ID. The regular installer completes the final restart. This test measures which writes survive on the tested virtual disk. Device caches may behave differently.

The installer suite accepts --export with an unused .vdi path to retain a verified independent clone of its clean installation. Normal test runs discard the target disks.

## Recovery ISO

Use build/ms5linux-recovery-x86_64.iso to inspect a file generation from a 64 GiB ms5linux installation in a temporary live shell. Only use disposable VirtualBox machines. The recovery program reads the disk through EFI and never writes it. **Boot a clone only.** In testing, VirtualBox EFI repaired a missing primary GPT header before starting the recovery program when the protective MBR was present. Keep the original detached. A guest program cannot prevent firmware writes.

1. Power off the source VM, preserve a separate backup and close disk editors. Substitute your own source filename and an unused destination.

~~~powershell
python tools/vdi.py clone build/test-target.vdi build/recovery-copy.vdi
~~~

2. Use the EFI64 test profile above. Attach only recovery-copy.vdi at SATA port zero and the recovery ISO as a DVD at port one. Boot the DVD. Check for the MS5 recovery banner before continuing.
3. Compare file counts and total UTF-8 text bytes for each valid generation. Press L to list names and byte lengths without showing file contents. Each page shows up to six files per generation in storage order. Press L again to advance or restart the list after the last page.
4. Press 1 for the newest valid generation or 2 for the previous generation if listed. Use the PS/2 keyboard or COM1. Press a single key without Enter. Esc or an unlisted choice halts the session. No valid choice is selected automatically.
5. Run ls and cat NAME to inspect files. Edits stay in RAM. Run shutdown to discard them. For a permanent copy, use [offline file recovery](#offline-file-recovery) on the powered-off original and specify the generation you inspected.

Recovery requires one fixed-media whole disk of exactly 64 GiB with 512-byte sectors. It refuses a preparation marker, multiple candidates and unknown layouts. It compares the primary GPT header and array with the build's reference, then tries the backup if needed. It reads the two 17-sector snapshots from the known root offset. CRC32, reserved bytes, filename, padding and UTF-8 checks use the persistent guest validator. Equal generations with different valid contents stop recovery. One valid snapshot or two identical copies give one choice. A firmware read error while loading the snapshots stops the session.

The selected copy starts a new RAM history. After firmware exit the recovery kernel uses the live backend and five embedded applications. No AHCI driver is active in this session. This is a file inspection tool for the experimental layout. It provides no authentication, device repair, export from RAM or system package rollback.

## Offline system verification

Close the VM and disk editors. Use a trusted local build from the same revision as the standard 128 MiB developer disk or 64 GiB installation. For example, check the developer VDI or substitute the path of an installed VDI.

~~~powershell
python tools/rescue.py build/ms5linux-x86_64.vdi --verify-system
~~~

The verifier locks the VDI for read-only inspection and checks its layout against the local EFI and program bundle after matching their hashes to the build manifest. It compares the protective MBR, both GPT copies, the entire 96 MiB EFI partition including unused sectors, and all five built-in program records. Success returns the disk UUID and a SHA-256 digest, starting LBA and sector count for each region. The evidence ZIP contains the developer image report at `build/system-inventory.json`.

A content mismatch stops at the first differing sector in the reported region and exits unsuccessfully. Preserve the source and check the build revision before attempting recovery. Older layouts and disks with added programs can differ legitimately. The settings files, the home volume and unpartitioned gaps are excluded, so a match says nothing about guest file health. Run [offline file recovery](#offline-file-recovery) separately to inspect both. This comparison relies on a trusted local reference and provides no boot-time authentication.

## Complete a name with Tab

Type at least one character of a command or supported argument, then press Tab on the guest keyboard or send a tab byte over COM1. For example, type `cal`, press Tab and add ` 8 * 9`. The line reads `calc 8 * 9`. Press Enter to run it. Up recalls the completed line.

Completion is case-sensitive. With files named alpha1 and alpha2, typing `cat al` and pressing Tab fills in `cat alpha`. Type the final digit yourself. Tab stops at an exact match and leaves unknown prefixes alone.

Use Tab with shell commands, keyboard layouts, VM subcommands, saved plan names for `vm open`, `vm show`, `vm update`, `vm plan` and optional names in `vm budget` and `vm fit`, and program names after `run` or the first `pair` position. It also works for source filenames such as `cat`, `cp` and `run wc`. The `previous` and `restore` commands search the older snapshot. Tab leaves destination names, replacement text and confirmation words alone.

## Edit a command line

Type `calc 4  5` with two spaces. Press Left twice, type `*` and press Enter. The result is 20.

Use Left and Right to move one text group, Home and End to jump, Backspace to remove the preceding group and Delete to remove the following one. Tab completes names only at the end. Enter submits the whole line from any position.

COM1 accepts ANSI cursor keys and Delete. Ctrl-A and Ctrl-E jump to the start and end, Ctrl-B and Ctrl-F move left and right, Ctrl-D deletes forward and Ctrl-U clears the draft. An unsupported escape sequence rejects the line at Enter. Clearing the draft cannot undo an input error or overflow.

The limit is 112 UTF-8 bytes. The shell uses the same grouping rules as Backspace for combining marks and joined emoji. Redrawing assumes one column per group, so wide glyphs and wrapped lines can display incorrectly on serial terminals.

## Recall shell commands

At the prompt, use Up for older commands and Down for newer ones. COM1 also accepts Ctrl-P and Ctrl-N.

Try `calc 6 * 7`, press Enter, then Up. Backspace over the 7, type 8 and press Enter. The result is 48. The original command is still available two steps back. If you started typing before pressing Up, return to the newest position with Down to retrieve your draft. Navigating away from an edited recall discards those unsent changes.

The shared keyboard and serial session retains seven nonempty submitted lines, including commands that returned errors. Invalid UTF-8 and overlong lines are excluded. Commands can contain file text, so avoid typing secrets. Clearing the screen leaves history available. Restarting the shell or rebooting starts an empty history. History does not consume filesystem slots.

## Inspect guest storage

This section and those up to [Offline file recovery](#offline-file-recovery) describe the 32 settings files. Type `cd /` first. Under `/home` the shell uses [folders and files](#folders-and-files) instead.

Run `df` to see whether the current root is on disk or in RAM, its snapshot generation and its occupied and free file slots. Each of the 32 slots holds up to 240 UTF-8 bytes. The three byte counts describe the current text payload, space for appending to existing files and capacity in unused slots. A full table can still have room for appends. These counts exclude metadata, the previous snapshot and the rest of the VDI.

~~~text
df
du
du draft
stat draft
~~~

`du` lists the byte length and name of each current file, then the total. Supply a name for a single file. `stat NAME` reports the byte length, remaining append space and length of the same name in the previous snapshot. A previous length of `absent` means the older table lacks that name. `unavailable` means there is no previous snapshot. None of these commands changes the generation.

For example, a file containing only `café` with a precomposed é uses five bytes and has 235 bytes left. Use `vm space` for the virtual disks described by saved plans. Their plan records count as ordinary text files here.

## Sort and limit guest output

Try these commands in a fresh live session.

```text
write first plum
write second apple
write third plum
ls | sort | head -n 2
sort first second third
cat first second third | sort -u | tail -n 1
previous | sort -r
```

The first pipeline prints `first` and `second`. The standalone sort prints `apple`, `plum`, `plum` on separate lines. The next pipeline prints one `plum`. The previous snapshot contains only `second` and `first` in descending order.

Start with `ls` for current names or `previous` for previous names. Use `cat NAME ...` for current contents in argument order, `previous NAME ...` for older contents or `sort NAME ...` for sorted current contents. Each single-line file contributes one row. Add filters from left to right.

- `sort` compares raw UTF-8 bytes. Combine `n` (numeric), `r` (descending) and `u` (first row per distinct key) in one flag, each letter once. For example, `ls | xargs du | sort -nr | head -n 3` lists the three largest files.
- `sort -n` reads a signed decimal prefix after leading whitespace. It stops at the first character outside that number. Missing numbers count as zero. Exponents are unsupported. Equal numbers keep input order even in reverse. For example, `-02.50 first` and `-2.5 tie` have equal keys.
- `uniq` collapses adjacent identical rows. Use `-d` for repeated runs, `-u` for singletons or `-c` to prefix each row with its count and a space. Counted rows must fit 240 bytes. Try `cat first second third | sort | uniq -c | sort -nr` to see `2 plum` followed by `1 apple`.
- `head` and `tail` select the first or last ten rows. Use `-n COUNT` for an unsigned decimal count. Zero selects nothing and a count above the row count selects everything.
- Tab completes filter names after a pipe, as in `ls | so` followed by Tab.

The shell buffers up to 32 row references within the usual 240-byte command limit. A missing file or invalid filter rejects the command before any rows print. Only these built-in sources and filters participate. There are no process pipes yet. The characters `|` and `>` in `write NAME TEXT` stay in the text. The separate `pair` command still schedules two independent programs.

## Select fields and calculate totals

Try these commands in a fresh live session.

```text
write east apples,12
write west pears,8
cat east west | awk -F, '{print NR,$2,$1}'
cat east west | awk -F, '{sum += $2} END {print sum}' > total
cat total
ls | xargs du | awk '{sum += $1} END {print sum}'
```

The first pipeline prints `1 12 apples` and `2 8 pears` on separate lines. The saved total is `20`. The last pipeline reports 18 stored bytes across all three files.

- `{print ...}` accepts comma-separated selectors. `NR` numbers rows starting at one. `NF` counts fields. `$0` keeps the entire row, `$1` selects its first field and `$NF` selects its last. Missing fields print as empty strings. A single space separates output columns.
- By default, repeated spaces separate fields and leading and trailing spaces are ignored. Use `-F,` to split at every comma, retaining empty fields. The separator can be one visible ASCII character except the pipeline operators `|` and `>`.
- `{sum += $1} END {print sum}` accepts one selector in place of `$1`. Empty input yields zero. Each selected value and the total must fit in an unsigned 64-bit decimal integer. Missing values, non-digits and overflow reject the command before redirection.
- This built-in subset recognizes the two forms above with optional surrounding single quotes. Use the spacing shown. Quotes do not escape pipeline operators. Each output row must fit in 240 UTF-8 bytes.

## Read files selected by a pipeline

Use `xargs` when one stage produces filenames and the next needs their contents or sizes. Try this in a fresh live session.

```text
write note1 pear
write note2 apple
ls | grep note | sort | xargs du
write names note2 note1 note2
cat names | xargs cat | paste -s -d , > fruit
cat fruit
cat names | xargs sort | head -n 1
```

The listing shows `4 note1` and `5 note2`. The saved file contains `apple,pear,apple`, and the last command prints `apple`.

- `xargs cat` returns one row per file in input order. `xargs sort` sorts the contents by UTF-8 bytes. `xargs du` prints stored byte counts and names. Tab completes these three operations.
- Each stage accepts up to 32 names across all rows. Spaces and row boundaries separate names. Repeated spaces and blank rows are skipped. Duplicate names count separately. Empty input yields zero rows.
- The source selects the snapshot for every lookup. For example, `previous | grep note | xargs cat` reads older versions. Redirection still writes to the current table.
- Names are never executed. Quoting, flags and arbitrary commands are unsupported. Missing or invalid names and excess arguments reject the entire pipeline before any rows print or files change.

## Substitute text in a pipeline

Try this in a fresh live session.

```text
write fruit red apple red pear
cat fruit | sed s/red/green/
cat fruit | sed s/red/green/g > fruit
previous fruit
cat fruit
```

The preview prints `green apple red pear`. The redirected command saves `green apple green pear` and keeps `red apple red pear` in the previous snapshot.

- Use `sed s/old/new/` for the first match in each row. Add `g` for all non-overlapping matches. Matching is literal and case-sensitive. Unmatched rows pass through unchanged.
- Use `#` instead of `/` to include slashes, as in `sed s#one/two#three#`. Spaces inside either string are significant. The shell reserves `|` and `>` for pipelines and redirection. Regular expressions, backreferences and escaping are unsupported.
- An empty replacement deletes matching text. A blank result is still one row for `wc -l`. Saving a blank row is rejected.
- Each output row must fit in 240 UTF-8 bytes. Changed substitution rows, formatted `xargs du` rows and generated `awk` rows share a 7,680-byte workspace per command. Exceeding either limit stops the pipeline before it prints any rows or saves a file.

## Match, extract and count pipeline rows

Try these commands in a live session.

```text
write east red apple
write west green pear
cat east west | grep apple | cut -f 1
cat east west | cut -f 2 | sort | paste -s -d ,
cat east west | grep -v pear | wc -l > total
cat total
```

The first pipeline prints `red`, the next prints `apple,pear`, and the saved count is `1`.

- `grep TEXT` keeps rows containing the case-sensitive literal text, including internal spaces. Use `-v` to exclude matches, `-x` for a whole-row match or `--` before a pattern starting with a dash. These options are mutually exclusive. There is no quoting for the pipeline operators `|` and `>`.
- `cut -c RANGE` and `cut -f RANGE [-d CHAR]` apply the [file selection rules](#extract-characters-and-fields) to each row. Selecting an absent field yields a blank row. Redirecting a single blank row fails and leaves the file unchanged.
- Finish with `wc -l` for rows, `wc -w` for space-separated words, `wc -c` for UTF-8 bytes or `wc -m` for Unicode code points. Each row contributes one line feed to byte and character counts. An empty stream counts as zero. A blank row counts as one line.
- Standalone `wc NAME` still reports words and stored bytes. For a file containing just `apple`, it reports five bytes. The pipeline `cat NAME | wc -c` reports six.

## Save pipeline output

Try this in a fresh live session.

```text
write first plum
write second apple
cat first second | sort | paste -s -d , > fruit
cat fruit
cat second >> fruit
previous fruit
previous fruit > fruit
cat fruit
```

The first read prints `apple,plum`. Appending produces `apple,plumapple` because `>>` inserts no separator. The previous snapshot still contains `apple,plum`. Redirecting that version back to `fruit` restores it.

- End a built-in `ls`, `cat`, `sort` or `previous` pipeline with `> NAME` to create or replace a file or `>> NAME` to append or create. Tab completes existing destination names.
- Select one row with `head -n 1` or `tail -n 1`, or combine rows with a final `paste -s`. The default separator is one space. Use `paste -s -d CHAR` for a single visible ASCII separator other than `|` or `>`. Omit the redirect to preview the joined row.
- Saving requires one nonempty row. Joined output and saved files each have a 240-byte UTF-8 limit, including any existing bytes when appending. The screen newline is excluded. Input files can also be destinations.
- A rejected command or identical replacement leaves both snapshots intact. A successful change replaces the previous snapshot with the state before the command. Live and recovery edits stay in RAM.

## Extract characters and fields

Use `cut NAME -c RANGE` to select Unicode code points or `cut NAME -f RANGE` to select fields in a guest text file. Tab completes the filename. For example, try these commands in a live session.

```text
write fruit pear,café,,lime
cut fruit -c 6-9
cut fruit -f 2-4 -d ,
cat fruit
```

The first selection prints `café`. The second prints `café,,lime`, preserving the empty third field. The file stays intact.

Positions start at 1. Use a single position, an inclusive range like `2-5`, a prefix like `-5` or a suffix like `2-`. A selection past the end prints a blank line. Zero, reversed ranges and values above the unsigned 64-bit limit give a usage message.

Each space separates fields by default. Use `-d` with one visible ASCII character to change the separator. Quotes have no special meaning. Character mode counts combining marks separately. This prototype reads one flat file and accepts one range per command.

## Browse settings files

At an empty prompt press F6 or type `files`. Over COM1 use Ctrl-L. The browser lists the settings files by name, shows byte sizes and previews the selection. Up and Down wrap at the ends. Left and Right move five entries, stopping at the first or last. Home and End jump directly. Enter opens the existing editor. Esc, F6 or Ctrl-G closes the browser. Without settings files the shell points to `ls` for the files under `/home`.

Use `files TEXT` to search file names and contents for a case-sensitive substring. For example, `files morning walk` treats the space literally. The search accepts up to 106 UTF-8 bytes. Only matches appear in the list. A long preview jumps to the first matching text when needed. Enter opens the entire file. Close the browser and press F6 at the prompt to clear the filter.

Press Space on a selection to read up to 240 bytes without opening the editor. Up and Down move through the results. Tab switches between the current file and the same name in the previous filesystem snapshot. This snapshot reflects the last filesystem change, which could have affected a different file. The reader reports when the snapshot or name is missing. Enter opens only the current version for editing. Space returns to the list with the filter and selection intact.

Press C in the list or current reader to copy the selection, or R to rename it. In the previous reader, C copies the older version to a new file. Each prompt accepts 1 to 16 ASCII letters, digits, dots, underscores or hyphens. The names `.` and `..` are reserved. Enter submits the name and Esc or Ctrl-G cancels. Existing names cannot be overwritten. Copies require a free slot. Renaming reuses the selected slot. Saving also advances the filesystem snapshot.

Press D in the list or current reader to review the selected name. Y or y removes the file immediately. Esc, Enter or another input event cancels and restores the selection and filter. Deletion replaces the previous snapshot. Run `deleted` before any further filesystem change to recover the file. The previous reader and recovery browser ignore D.

## Recover a missing file

Run `deleted` to see names that existed in the previous filesystem snapshot and are absent now. This includes the original name after a rename. Use Up and Down to browse, Home and End to jump, and Esc to leave. Enter copies the selected text to an editable draft. Press Enter again to save under its original name or Esc to cancel. Saving checks for a free slot and refuses to overwrite a current file.

Each filesystem commit replaces the previous snapshot. If multiple names are missing, recovering one replaces the snapshot that contained the others. To keep current files and restore every missing name, run `recover`. Review the names and use `recover confirm` as the next filesystem command. This saves the combined table in one generation and keeps the pre-recovery table as the previous snapshot. If the combined table exceeds 32 slots, nothing is saved. A renamed file can appear under both names after recovery. Use `rollback` to preview replacing the entire table instead. Live history disappears at shutdown.

## Edit a note

Start with `new note`, type `Hello` at the editor prompt and press Enter. The shell checks for an existing file when opening and saving. Canceling a new note leaves no file. Type `edit note` and press Enter to open its existing contents. The cursor starts at the end. Use Home, End, arrows, Delete and Backspace, or Ctrl-U to clear the line. Press Enter to save. Esc on the keyboard or Ctrl-G over serial cancels immediately. Use `cat note` to read the result. A changed save makes the old file available through `previous note` until the next filesystem change.

The editor accepts a single nonempty line up to 240 UTF-8 bytes, the full file capacity. Invalid input, overflow and empty submissions return to the shell without saving. The live ISO loses changes at shutdown.

## Find and replace text in the shell

Use `find TEXT` to list current files whose name or contents contain the exact text. Each matching name appears once. Matching is case-sensitive and preserves the original UTF-8 encoding. Use `grep NAME TEXT` to display a matching file.

~~~text
write menu café / café
find café
preview menu |café|tea room|
cat menu
replace menu |café|tea room|
cat menu
previous menu
~~~

Preview shows `tea room / tea room` and leaves the file unchanged. Replace applies the expression to the current file immediately. It needs no prior preview. Check `previous menu` for the original text before making another edit.

Use `/old/new/`, `|old|new|` or `#old#new#`. Choose a delimiter absent from both strings. Spaces inside the strings are significant. The shell replaces all non-overlapping matches from left to right and skips the inserted text. For example, `replace menu # / ##` removes the spaced slash. There are no regular expressions or escape sequences.

The search text must be nonempty. The result must fit in 1 to 240 bytes. An invalid expression, missing match, unchanged result or size error leaves both snapshots intact. Replacement reuses the existing file slot even when all 32 slots are occupied.

## Repair a damaged snapshot

After `WARN recovered single snapshot`, inspect your files and run `repair` to see the surviving generation. If you need to salvage anything from the damaged copy, shut down and preserve a disk clone before any write. To replace the damaged copy, run `repair confirm` as the next filesystem command. A different filesystem command or shell restart cancels the preview.

The guest checks both copies against their mounted bytes, writes only the damaged slot and verifies the result. Both copies now hold the same generation. Rollback becomes available after the next edit. A normal edit also replaces the damaged copy. If both snapshots are valid, repair leaves them alone. Live and recovery sessions cannot repair a disk.

## Roll back the guest file table

Run `rollback` to preview the previous MS5FS002 generation. The list shows what applying it would add, modify and delete. A rename appears as two entries. Read the list before proceeding.

Run `rollback confirm` as the next filesystem command to replace **all guest files**, including preferences and VM plans. Another filesystem command or a shell restart cancels the preview. A single-file `revert` preview cannot authorize this operation. Missing history and identical file sets cannot be confirmed.

A successful rollback creates a newer generation. To undo it, preview and confirm again before making another change. No free file slot is needed. The active display and keyboard stay unchanged until you reload settings or reboot. Live and recovery sessions change RAM only. This command does not change installed programs, firmware or partitions.

## Recover a file in the shell

**Stop editing as soon as you notice a mistake.** The filesystem keeps one previous snapshot for the entire volume. Every successful file change, including a VM plan edit or a restore, replaces it. A read or rejected edit preserves it. Use offline recovery on a copy of the disk if you need several older files or want to keep both versions on a full volume.

Run `changes` to compare filenames and contents with the previous snapshot. It lists added, modified and deleted names without printing file contents. A rename appears as an addition and a deletion.

Use `previous` to list the earlier filenames and `previous NAME` to read a file. To keep both versions of an overwritten file, supply an unused destination name.

~~~text
write draft first
write draft revised
previous
previous draft
restore draft earlier
cat earlier
cat draft
~~~

Expect `first` in earlier and `revised` in draft. Immediately after deleting a file with `rm draft`, use `restore draft draft` to recover it under its original name. Restore requires a free slot and never replaces a current file. If all 32 slots are occupied, **do not delete a file to make room**. That would replace the snapshot you need.

### Revert an overwritten file on a full volume

For a file marked modified, run `revert NAME` to display the current and previous text. Stop there to cancel. To replace the current version, enter the confirmation shown in the preview as the next filesystem command. For example, if note was overwritten, use the following sequence.

~~~text
changes
revert note
revert note confirm
cat note
previous note
~~~

The preview expires on the next filesystem command, including a read or failed confirmation. Preview again if needed. A confirmed revert uses the existing file slot and leaves the displaced contents in the previous snapshot until the next edit. To undo it immediately, preview and confirm again. Use `restore` for deleted files.

On a persistent disk, history survives a restart when both snapshots validate and have different generation numbers. Equal initial copies or a single valid copy give `error: no previous snapshot`. Live and recovery sessions start without history. Their first edit saves the initial RAM file list for that session only. Recovery never offers the unselected disk generation through this command. Shutdown discards all RAM edits.

## Offline file recovery

Use a trusted local build to recover text files from a powered-off standalone 128 MiB developer VDI or a 64 GiB installed VDI. Keep the original and a separate backup. Close VirtualBox and other editors. Inspect first. Substitute your own paths and choose an unused output name.

~~~powershell
python tools/rescue.py build/test-target.vdi
python tools/rescue.py build/test-target.vdi --restore build/recovered.vdi
~~~

Inspection reports the disk UUID, capacity, matching GPT copies, valid generation numbers and file counts. An invalid snapshot appears as null. The newest valid snapshot is selected by default. To recover an earlier version separately, append --generation 1 to the restore command if inspection lists generation 1. Use a different output filename for each restore. Only the two most recent snapshots can be available. Boot the new disk alone on SATA port zero, check ls and cat, and retain the source until you verify the contents.

The report includes the [home volume](#home-volume-ms5fs003) with its generation, number of items and used bytes, or the reason why it cannot be read. A restored disk receives an unchanged copy of the whole home partition, damaged or not. Use [tools/home.py](#folders-and-files) to copy single files out of it.

The host tool also recognizes the layouts of earlier releases, with four or five programs and no home partition. It reports `previous_layout: true` in JSON and restores their settings files into the current layout with a new home volume. This is a copy to a new VDI. The recovery ISO still requires its matching partition layout. For an interrupted installation always use the original matching installer.

The tool locks the source read-only and requires at least one exact GPT header and array match for the supported layout. It never follows partition offsets from the source. It checks both MS5FS002 snapshots for CRC32, reserved bytes, padding, unique valid names and printable UTF-8. Conflicting copies with equal generation numbers stop recovery. If the installation marker remains, use the matching installer instead. If neither GPT or neither snapshot is usable, preserve the source and restore from backup.

The destination is a new dynamic VDI with a new UUID, the same virtual capacity and two identical generation-zero snapshots. Only the selected files transfer. The EFI loader and five bundled programs come from the local build after SHA-256 comparison with its manifest. The manifest must be trusted independently. The home partition transfers as it is. Extensions and unused sectors outside it do not. The VDI writer stages, flushes and rereads allocated blocks before publishing without replacement. This host tool provides file recovery only. Package rollback and in-place repair remain open.

### Recover selected older files

When two distinct valid generations survive, compare them before restoring. This example assumes generation 1 contains an earlier version of `profile`. Substitute the older generation number and filename from your comparison.

~~~powershell
python tools/rescue.py build/test-target.vdi --compare
python tools/rescue.py build/test-target.vdi --generation 1 --copy-file profile earlier
python tools/rescue.py build/test-target.vdi --generation 1 --copy-file profile earlier --restore build/combined.vdi
~~~

The comparison prints filenames grouped as `older_only`, `latest_only` and `changed`. It omits contents and unchanged names. The second command previews the selection. The last command writes a fresh disk containing all files from the latest valid snapshot plus the older copy named `earlier`. Boot that disk and check both `cat profile` and `cat earlier`.

Repeat `--copy-file NAME DEST` to recover multiple files. An older-only file can use its original name. Each destination needs an unused valid name and a free slot in the newest snapshot. If any selection fails, no disk is published. Keep the source offline between preview and restore. Each run rereads the disk. Without `--copy-file`, `--generation` still restores the whole selected snapshot.

## Offline machine profiles

The development host can prepare stopped machines without a hypervisor. The manager cannot start guests. It uses the same Python standard library and first-party VDI codec as the image builder. It stores a versioned registry in ~/.ms5linux/machines. Pass --root DIRECTORY before the action for a separate private registry. Use a trusted local filesystem that supports hard links.

~~~powershell
python tools/machine.py create Installer --review
python tools/machine.py create Installer
python tools/machine.py list
python tools/machine.py show Installer
python tools/machine.py check Installer
~~~

Creation defaults to the M2 sizing preset with two vCPUs, 4096 MiB RAM and a blank 65536 MiB dynamic VDI. Use --size-mib for a different dynamic capacity, --fixed-mib for a fully allocated disk or --disk PATH to attach an existing stopped disk. Creation checks free space for initial allocation. Allow additional space for later dynamic growth. Each machine records a stable ID, UEFI, AHCI, PS/2 and 128 MiB video memory. Networking and shared folders are disabled. Use the name or ID for later commands. A review previews settings with a provisional ID. It creates no disk or saved profile. Omit --review to save.

### Check registered machines together

Run this on the development host with the selected machines stopped. Supply one or more registered names or machine IDs.

```text
python tools/machine.py check-group Work Lab
```

- `machines` follows the requested order. Each entry shows the current disk allocation, saved boot order and effective order for the next handoff. The command leaves one-time boot choices intact.
- `budget` compares the combined vCPU and RAM requests with the manager's logical CPU limit and currently available memory. RAM accounts for a 1 GiB host reserve and 128 MiB of video memory per machine.
- `volumes` groups attached disk UUIDs by filesystem device. Each `growth_bytes` entry compares the space needed for all those VDIs to grow to full file length with one free-space sample. Existing file lengths are already accounted for. Fixed disks add zero growth. ISO-only profiles use CPU and memory but add no VDI growth.

For example, two disks with 3 MiB and 5 MiB of remaining growth on a volume with 6 MiB free produce a 2 MiB shortfall. Free space on other volumes cannot cover it. These estimates exclude filesystem overhead, sparse-file allocation and quotas that differ between directories on the same device.

The manager rejects repeated profiles, empty boot orders, busy or mismatched VDIs and changed ISOs. Resource shortfalls appear in the report so you can compare alternatives. The manager releases all VDI locks when the check finishes. It reserves no resources and cannot start a VM. Use [guest plan comparison](#compare-selected-plans-on-the-host) for proposed imports.

### Profile firmware variables

The host manager stores nonvolatile test data for each stopped machine in its private registry. Use a disposable profile and synthetic values. The example writes three bytes, lists metadata, reads the bytes and removes the entry.

~~~powershell
$vendor = "8b52bf56-0eee-4406-a9e6-fd6456bea623"
python tools/machine.py firmware Lab $vendor TestMarker --set 0100ff
python tools/machine.py firmware Lab
python tools/machine.py firmware Lab $vendor TestMarker
python tools/machine.py firmware Lab $vendor TestMarker --delete
~~~

Each key pairs a nonzero vendor UUID with a case-sensitive name of 1 to 64 ASCII letters, digits, dots, underscores or hyphens. Supply 1 to 4096 bytes as continuous hexadecimal pairs. A machine holds up to 64 entries and 32768 value bytes. Replacing an entry charges only the new length. Listing shows keys and sizes. A single-key read returns the value as lowercase hex.

The optional registry field `firmware` indexes stores by machine UUID. Existing profiles start empty. Disk cloning, reattachment and reuse of a display name do not transfer values. Unregistering a profile discards its variables along with its settings and preserves media. Use the current manager for all edits. Older managers cannot maintain this field on unregister.

The registry and command history can contain plaintext values. Use no secrets. This experiment covers backing storage only. It has no guest runtime interface, authenticated writes, boot policy effects or access to host or VirtualBox firmware.

### One-time boot selection

Use `--boot-first` to set the saved order and `--boot-next` to select a medium for one handoff. You can set both when creating a profile or importing a guest plan. For example, review and create an installer profile that prefers the disk after its first handoff.

~~~powershell
python tools/machine.py create Work --install-ms5 --boot-first disk --boot-next iso --review
python tools/machine.py create Work --install-ms5 --boot-first disk --boot-next iso
python tools/machine.py check Work
python tools/machine.py consume-boot Work
~~~

For an installer plan saved as Lab, repeat both options at confirmation. Replace TOKEN with the value from the first command.

~~~powershell
python tools/machine.py import-profile build/working.vdi Lab --boot-first disk --boot-next iso
python tools/machine.py import-profile build/working.vdi Lab --boot-first disk --boot-next iso --confirm TOKEN
~~~

Check `next_medium` and `effective_boot_order` in the review. The import token covers the one-time choice even when it matches the saved priority. A new disk receives its UUID during publication, so its one-time binding appears in the saved profile. The installer and recovery presets require ISO priority for the first handoff.

For an existing stopped profile with both media attached, use `configure`. The `consume-boot` command prints the plan for an external launcher without starting the machine.

~~~powershell
python tools/machine.py configure Lab --boot-first disk --boot-next iso --review
python tools/machine.py configure Lab --boot-first disk --boot-next iso
python tools/machine.py check Lab
python tools/machine.py consume-boot Lab
python tools/machine.py check Lab
~~~

Read `effective_boot_order` for this handoff and `machine.boot_order` for the persistent order. The first check and the handoff return ISO first. The second check returns disk first. Use `--boot-next disk` to prefer the disk once or `configure Lab --boot-next clear` to cancel. A review and repeated checks preserve the pending choice.

The optional `boot_next` field belongs to one registry profile. It records the medium, path and VDI UUID or ISO SHA-256. Detaching or replacing that attachment clears the choice. Failed media checks, resource checks or registry writes leave it pending. The manager commits consumption under the registry lock before returning the plan. If the caller exits after commit or launch fails, set the override again. The launcher still needs to secure the media and apply the plan. This host prototype does not edit VirtualBox NVRAM or provide guest firmware variable services.

### Rename a stopped machine

Use the current name or machine ID to select the profile. Preview the change, then repeat without `--review` to save it.

~~~powershell
python tools/machine.py configure Lab --rename "Project One" --review
python tools/machine.py configure Lab --rename "Project One"
python tools/machine.py show "Project One"
~~~

Names must contain 1 to 80 printable characters after trimming surrounding whitespace. The manager compares names using Unicode case folding. Changing only capitalization is allowed. Another profile's name and all registered machine IDs are reserved.

The machine ID, media paths, disk UUID, firmware variables and one-time boot choice survive a rename. A guest plan stored inside the VDI keeps its own name. Use the machine ID in scripts that must continue working across display name changes. A rename can accompany resource or media changes in the same `configure` command. The manager checks the combined configuration before saving it.

### Clone a stopped machine

Power off the source VM and release its media. On the development host, substitute its name or profile ID for `Lab` and choose an unused name for the copy.

~~~powershell
python tools/machine.py clone-profile Lab Copy --format dynamic --review
python tools/machine.py clone-profile Lab Copy --format dynamic
python tools/machine.py check Copy
~~~

Review `machine.disk.file_bytes` for the planned VDI length. Review creates no disk or profile and reserves no space. The second command rechecks the current source and generates fresh IDs and a new path. Omit `--format` to retain the original allocation format or use `--format fixed` for a fully allocated copy. A diskless profile stays diskless and rejects format conversion.

The copy keeps CPU count, RAM, persistent boot order and the same read-only ISO attachment. It starts with empty firmware variables and no one-time boot override. The disk has its own UUID and storage. All guest files and identifiers inside it are copied unchanged. A prepared installer target requires a new installer preset. After an interrupted publication, inspect `python tools/machine.py disks` for a recovered detached copy before retrying.

### Standalone managed disks

Use create-disk and clone-disk to populate the disk inventory without creating a VM. These host commands need no guest RAM reservation, vCPU allocation or running hypervisor. Use only disposable standalone VDIs, with the source powered off and released by other editors. Keep a separate backup.

~~~powershell
python tools/machine.py create-disk --size-mib 1024 --review
python tools/machine.py create-disk --size-mib 1024
python tools/machine.py clone-disk --disk build/ms5linux-x86_64.vdi --format fixed --review
python tools/machine.py clone-disk --disk build/ms5linux-x86_64.vdi --format fixed
python tools/machine.py disks
~~~

Creation defaults to a 65536 MiB dynamic VDI. The accepted range is 1 through 262144 MiB. For clones, choose exactly one source using --disk PATH or --disk-id UUID. Omit --format to keep the source format. Review checks available space and reports a provisional path, capacity_bytes, allocated_blocks and file_bytes. It publishes nothing. Use the UUID from the saved result, since review does not reserve the disk or its name.

The next example converts a fixed disk to dynamic storage and attaches the new disk to a stopped machine. Substitute the source and result UUIDs from your inventory.

~~~powershell
python tools/machine.py clone-disk --disk-id SOURCE_UUID --format dynamic --review
python tools/machine.py clone-disk --disk-id SOURCE_UUID --format dynamic
python tools/machine.py create Guest --disk-id RESULT_UUID
~~~

A fixed disk writes every logical block. A dynamic clone scans mapped 1 MiB blocks under the source lock and omits blocks containing only zeros. This can make review of a large fixed source slow. Free and zero blocks read as zeros. Both formats use a 2 MiB header and map. The estimate covers the VDI file itself. Allow additional space for registry updates, filesystem overhead and later growth. Publication uses the same staged verification and [interruption recovery](#interrupted-profile-changes) as profile creation.

Clones have fresh VDI identifiers and no parent dependency. File contents, guest partition identifiers and any installer preparation marker are copied exactly. Use --install-ms5 to create a fresh installation target with a unique marker.

### Open a stopped VM handle

Try these commands in a fresh session with a free file slot and an unused plan name.

```text
vm create Demo 1 512 dynamic 8
vm open Demo
vm handles
vm close 1
```

Use the number printed by `vm open`. Up to four handles can coexist. Opening a plan captures its name, vCPU count, RAM size and disk capacity. Later edits or deletion leave existing handles unchanged. You can open the same plan twice. Each handle starts with two private 4 KiB pages at the beginning and end of its guest address range. No host disk is opened or created and no guest CPU starts.

To start with a [saved RAM disk](#save-and-restore-a-ram-disk), run `vm open Demo backup` with an 8 MiB archive named `backup`. Use `vm open Demo backup previous` to read the archive from the preceding filesystem snapshot. Both commands use the current plan. The plan must have a disk of exactly the archived capacity.

Each open loads a private RAM copy directly into the handle. This works even when all four detached disk slots are occupied. Writes leave the saved archive unchanged. To keep changes, [save the attached disk](#save-and-restore-a-ram-disk) before closing.

Closing a handle clears and releases its pages. Shell restart and guest shutdown close all handles. IDs stay retired until reboot. The saved plan remains available after close.

### Transfer a virtual sector

Use a fresh shell and unused filenames. Substitute the handle number returned by `vm open` if it differs.

~~~text
vm create TestDisk 1 512 dynamic 8
vm open TestDisk
write sample hello
vm load 1 0 sample
vm sector 1 write 16383 0
vm sector 1
vm sector 1 read 16383 512
vm verify 1 512 sample
vm close 1
~~~

Expect one occupied sector and five verified bytes. The first number after `read` or `write` is the zero-based disk sector. The second is a byte offset in the handle's guest memory. A write copies 512 bytes from memory into the RAM disk. A read copies a sector back into writable memory. Every touched page must be mapped.

Fixed, dynamic and installer plans start with a blank volatile disk. Diskless plans reject sector commands. Up to 64 sectors can hold nonzero data anywhere within the planned capacity. Unwritten sectors read as zeros. Writing 512 zero bytes releases a slot. Use `vm sector ID` to check usage. Stop any paused diagnostic before accessing the disk.

**Closing a handle discards its attached disk.** Detach first to keep it in the same shell session. No VDI file or installation marker is created.

### Inspect changes between RAM disks

Use `vm media diff 2 1` to compare two detached disks. The left column
shows bytes from disk 2 and the right column shows bytes from disk 1.
For a larger second disk, add `extended` to treat the extra space on
the left as zeros. Equal disks return `Different sectors=0` immediately.

- Left and Right (or P and N) cycle through changed sectors in address order.
- Up and Down page through changed bytes within the selected sector.
  Home and End jump to the first and last pages of changes.
- Offsets are hexadecimal within the sector. A dot represents a
  nonprintable byte. Esc or Enter returns to the prompt.

The viewer reads both disks without modifying either. Use `vm media compare`
for a count or `vm media view` to see the surrounding unchanged bytes.

### View a RAM disk sector

Run `vm media view 1 0` for sector zero of detached disk 1. For a stopped
VM with a disk attached, use `vm media view attached 1 0` with its handle
ID. The last argument is a decimal logical block address (LBA).

Each screen shows 64 bytes. The left column gives the hexadecimal offset
within the 512-byte sector. Each row shows eight hex bytes and their ASCII
text. A dot represents a nonprintable byte.

- N and P jump to the next or previous 64-byte page containing at least
  one nonzero byte. They wrap at the disk boundaries. On an empty disk the
  cursor stays in place. The header counts occupied sectors, so several
  pages of data in one sector count once.
- Up and Down move one page. Home and End select the first and last pages.
- Left and Right change sector while keeping the page. Navigation stops
  at the disk boundaries.
- Press Esc or Enter to return to the shell. Over serial, Ctrl-G also exits.

Reading an unwritten sector shows zeros without allocating disk storage.
The viewer clears pending edit confirmations. Preview any planned write
again after viewing the disk.

### Edit detached RAM disks

Start with a fresh boot. The commands below work without a VM or hardware virtualization. Use the disk IDs printed by the shell if they differ.

~~~text
vm media create 8
vm media inspect 1
vm media clone 1
vm media compare 1 2
vm media
~~~

Expect two independent blank disks of 8 MiB each and zero different sectors. Creation accepts whole MiB from 1 through 262144. A blank disk reserves no data frame. Inspection shows the planned capacity, bytes allocated for sector data and the nonzero sector numbers in slot order. The first nonzero write allocates a 4096-byte frame. Each frame holds eight sectors. A disk can use up to eight frames (32 KiB). Writing zeros to the last occupied sector of a frame releases that frame.

Clone a detached disk to keep an independent copy before experimenting. Both disks count toward the four detached slots. By default, compare accepts distinct detached disks of equal capacity and counts differences by sector number, including sectors present on only one disk. To transfer a sector to or from guest memory, attach the disk to a stopped handle. For direct edits, leave it detached.

The following example copies a shell file into disk 1, checks the result, then clears the entire sector. Review the changed byte count before each confirmation.

~~~text
write sample hello
vm media patch 1 0 507 sample
vm media patch 1 0 507 sample confirm
vm media verify 1 0 507 sample
vm media compare 1 2
vm media zero 1 0
vm media zero 1 0 confirm
vm media compare 1 2
~~~

Sector numbers and byte offsets start at zero. The whole file must fit from the offset through byte 511. Patch preserves all other bytes. Verify reports the number of differing bytes in that range. Expect zero differences for the file and one differing sector between disks until you clear it.

Enter the printed confirmation as the next filesystem command. An unchanged sector needs no confirmation. At the 64-sector limit you can still edit an occupied sector or clear it to free a slot. Saved archives stay unchanged until you explicitly save or update them.

To grow the 8 MiB disk while keeping the original, run the following commands. Substitute the new disk ID printed by the clone command for 3.

~~~text
vm media clone 1 16
vm media compare 1 3 extended
vm media inspect 3
~~~

The optional size is the total capacity in MiB, up to 262144. Shrinking is refused. The clone starts with the same data and zero-filled extra space. The 64 nonzero sector limit still applies. Growth leaves any partition layout and filesystem sizes unchanged.

Use `extended` only when the second disk is larger. Expect `Different sectors=0` for a fresh clone. The count includes changes within the original capacity and every nonzero sector beyond it.

**RAM disks disappear on shell restart or shutdown.** Save an archive first to keep a copy on a persistent root. Use the [offline disk editor](#offline-disk-editor) on the development host for VDI files.

### Save and restore a RAM disk

Choose an unused archive name of up to 13 filename characters. To save the disk in stopped VM handle 1 without detaching it, run the following commands on a persistent boot.

~~~text
vm media preview attached 1 backup compact
vm media save attached 1 backup compact
~~~

The disk stays attached and writable. Saving needs no detached slot. Stop any paused diagnostic first. To replace this archive after more edits, run `vm media update attached 1 backup` and review the printed confirmation.

For a detached disk, check its ID with `vm media`. As an alternative to the example above, save detached disk 1 with these commands.

~~~text
df
vm media save 1 backup
~~~

Wait for `flushed`. On the live and recovery ISOs, `saved in RAM only` means the archive also disappears at shutdown. On a later boot of the same persistent guest, run the following commands.

~~~text
vm media restore backup
vm media
~~~

Restore creates an independent detached disk with a fresh ID. Use that ID to [attach it to an empty drive](#move-a-ram-disk-between-stopped-handles). Subsequent writes change only the RAM copy. Save again under a new name to keep a separate copy or update the existing archive as described below.

By default, a blank disk uses one file, one nonzero sector uses three files, eight use 24 and eleven use all 32. For 12 to 64 nonzero sectors the shell automatically skips empty 32-byte groups. Use `vm media save 1 backup compact` to request this format for smaller disks too. A disk with one occupied group in each of 64 sectors uses 14 files. Dense data can exceed the 7,680-byte limit even in compact mode. Updates keep compact archives compact.

Run `vm media preview 1 backup` or `vm media preview 1 backup compact` to check destination names, required slots and remaining free slots. Preview writes nothing and reserves no names. Save repeats these checks. A larger RAM disk stays usable in memory after a refused save. If an archive fills all 32 slots, try compaction first. If it cannot shrink, export it to a separate VDI on the host before freeing slots. To work with the disk inside the guest, restore it to RAM first and verify its detached ID before removing the saved archive to make room for a VM plan. Keep the base file and numbered parts together, for example `backup`, `backup.01` and `backup.02`. Save refuses existing filenames and insufficient free slots before changing the filesystem. All parts are ordinary readable text files. Editing, renaming or removing a part can prevent restore.

### Compact a saved RAM disk

Run `vm media compact backup` to check how many file slots you could reclaim. The shell validates the saved archive and reports the old and new slot counts. No detached disk or free file slot is needed. If the preview shows savings, enter the following as your next filesystem command.

~~~text
vm media compact backup confirm
~~~

The shell validates the archive again and replaces it in one filesystem generation. It leaves unrelated files alone. If no slots can be freed, the current and previous generations stay unchanged. Before another save, you can restore the original with `vm media restore backup previous`. Compaction frees guest file slots only. The host VDI keeps its allocated blocks.

### Update a saved RAM disk

Use a disk of the same capacity as the saved archive. For detached disk 3 and archive `backup`, preview the change first.

~~~text
vm media update 3 backup
~~~

Review the count of changed sectors and the old and new file slot counts. To replace the saved disk, enter the exact confirmation shown as the next filesystem command.

~~~text
vm media update 3 backup confirm
~~~

The update reuses existing archive slots, removes unneeded parts and checks all additional names and space before saving. It refuses incomplete or damaged archives. Identical contents leave the filesystem generation unchanged. The detached disk remains available.

To recover the old disk immediately after an update, run `vm media restore backup previous`. This reads the archive from the previous filesystem snapshot into a new detached disk. **Another filesystem save can replace that snapshot.** Keep a separate backup for longer retention. On a live boot both generations are volatile.

### List and remove saved RAM disks

Run `vm media archives` for the current filesystem snapshot or `vm media archives previous` for the preceding snapshot. The shell checks files beginning with `MS5RAM01` or `MS5RAM02` and reports each valid archive's capacity in MiB, nonzero sectors and file count. Invalid candidates are listed separately. A missing header cannot be discovered this way. Use `ls` to look for orphaned parts.

To remove a saved archive, preview the exact filenames first. For example, run `vm media remove backup`. Check every listed name. To proceed, type `vm media remove backup confirm` as the next filesystem command. Any intervening filesystem command cancels the preview.

Removal validates the archive again and clears only its listed files in one snapshot commit. It leaves attached and detached RAM disks alone. Damaged archives cannot be removed as a group. After a successful removal, `vm media restore backup previous` can recover a detached copy until the next filesystem save replaces the older snapshot. Removal does not securely erase data.

### Exchange guest archives with standalone VDIs

Build locally first. Power off the guest, close its media and work on disposable copies. The examples assume `build/working.vdi` holds the `backup` archive saved above. Use unused destination paths.

~~~powershell
python tools/ramdisk.py export build/working.vdi backup build/data.vdi --review
python tools/ramdisk.py export build/working.vdi backup build/data.vdi
python tools/vdi.py inspect build/data.vdi --scan
python tools/ramdisk.py import build/working.vdi imported build/data.vdi build/rebuilt.vdi --review
python tools/ramdisk.py import build/working.vdi imported build/data.vdi build/rebuilt.vdi
~~~

Export creates a standalone dynamic VDI containing the archived sectors at their original addresses. Other sectors read as zero. Add `--fixed` to both export commands to allocate the entire capacity. A large fixed export can require up to 256 GiB plus metadata. The archive supplies only disk contents. It does not install a bootloader.

Import reads a fixed or dynamic VDI containing up to 64 nonzero 512-byte sectors if the archive fits. Add `--compact` to the import command to skip empty groups for smaller disks. Use `--review` to check the file count without creating an image. It creates a **new bootable ms5linux guest** with the selected guest files plus the archive, local boot and application binaries and two identical generation-zero snapshots. This starts a new history. Boot the rebuilt guest and run `vm media restore imported`. Use `vm media compare` with the IDs of the restored original and imported disks to check equality.

Both commands select the newest valid guest snapshot by default. Use `--generation N` to select a specific valid snapshot. Review validates the inputs and estimates the output file length and space shortfall without writing. Actual conversion repeats the checks. The JSON capacity and file length describe the output VDI. Neither command edits its inputs.

### Move a RAM disk between stopped handles

Start in a fresh boot with unused names. Replace the example numbers with the handle and disk IDs printed by your shell.

~~~text
vm create Source 1 512 dynamic 8
vm create Target 1 512 fixed 8
vm open Source
write sample hello
vm load 1 0 sample
vm sector 1 write 7 0
vm media detach 1
vm close 1
vm media
vm open Target
vm media detach 2
vm media attach 2 1
vm sector 2 read 7 0
vm verify 2 0 sample
vm media
~~~

Expect five verified bytes. The first detach preserves the source disk as disk 1. The second sets aside the target's blank disk as disk 2. Attach takes the handle ID first and the detached disk ID second. It moves the disk and retires its ID. The target must be stopped with an empty drive and the same planned capacity. Diskless plans cannot receive disks.

Run `vm media` to list up to four detached disks and their sector counts. If all slots are occupied, attach one to a compatible empty drive or discard an unwanted disk. In this example `vm media discard 2 confirm` permanently releases the blank disk. **A shell restart or shutdown clears all RAM disks, including detached ones.**

### Copy a stopped VM handle

Use `vm copy ID` to try a change on an independent copy of a stopped diagnostic. In a fresh live session, try the following commands. Substitute the IDs returned by `vm open` and `vm copy` if they differ.

~~~text
vm create Demo 1 512 dynamic 8
vm open Demo
vm map 1 1 1
write sample ABCD
vm load 1 4094 sample
vm protect 1 1 1 ro
vm copy 1
vm close 1
vm verify 2 4094 sample
vm pages 2
vm close 2
~~~

Expect `Verified bytes=4` and page 1 listed as read-only. The new handle keeps the original name, vCPU count, RAM size, page contents and permissions. Each mapped page costs another 4 KiB, up to 72 KiB per handle. A populated RAM disk adds up to 32 KiB and is copied independently. Unmapped ranges stay unbacked. Later changes to one handle leave the other intact.

The copy needs a free handle slot. Resume the source diagnostic to completion or stop it first. Copying leaves saved plans and disks untouched. For a persistent host profile with its own VDI, use [clone-profile](#clone-a-stopped-machine).

### Compare stopped VM memory

Use `vm diff LEFT_ID RIGHT_ID` with two distinct stopped handles of the same RAM size. In a fresh live session, try the following commands. Adjust the IDs to match the output of `vm open` and `vm copy`.

~~~text
vm create Demo 1 512 dynamic 8
vm open Demo
vm map 1 1 1
vm copy 1
vm diff 1 2
write sample ABCD
vm load 2 4094 sample
vm protect 2 1 1 ro
vm diff 1 2
vm close 2
vm close 1
~~~

Expect `Different VM pages=0` after the copy. The four-byte write starts two bytes before the page boundary. The second comparison reports both changed pages and counts page 1 once even though its permission also changed.

~~~text
Page 0 contents
Page 1 contents permissions
Different VM pages=2
~~~

`left-only` and `right-only` identify a page backed on just one handle, even when it contains only zeros. The comparison prints no guest bytes and ignores plan names, CPU counts and disks. Finish or stop any paused diagnostic first.

### Manage private guest pages

While handle 1 is open, try the following commands.

```text
vm map 1 10 3
vm pages 1
vm handles
vm unmap 1 11 1
vm pages 1
```

The first command assigns pages 10 through 12. With the two fixed pages, `vm handles` reports 20 KiB backed. Removing page 11 leaves 10 and 12 assigned. Page numbers start at zero and refer to 4 KiB guest pages. Use the ID from `vm open` in place of 1.

Both `vm map ID FIRST_PAGE COUNT` and `vm unmap ID FIRST_PAGE COUNT` require positive decimal arguments. The first and last pages stay fixed. You can assign up to 16 additional pages per handle, for 72 KiB total. Mapping requires the entire range to be free. Unmapping requires every page in the range to be assigned and writable. A failed request leaves all pages unchanged. Released pages are cleared. These commands only change the kernel's software mapping for a stopped VM.

### Load a file into stopped VM memory

Start with a fresh session and two unused file names. Substitute the ID printed by `vm open` if it differs.

```text
vm create Demo 1 512 dynamic 8
vm open Demo
write message hello
vm map 1 1 1
vm load 1 4094 message
vm protect 1 0 2 ro
vm pages 1
vm verify 1 4094 message
vm close 1
```

The five bytes start two bytes before the end of page zero and continue onto page one. `vm load ID BYTE_OFFSET FILE` copies the current MS5FS002 file into the stopped handle. `vm verify ID BYTE_OFFSET FILE` compares the current file with those bytes. Use a decimal guest physical byte offset. Tab completes the file name.

Files must contain 1 through 240 bytes. The full range must be backed before either command proceeds. Loading overwrites only the selected bytes. Verification reports a count or an error without printing the contents. Neither command changes the disk, starts a processor or executes the data. Later file edits leave the copy in memory alone. Closing the handle discards it.

### Protect stopped VM pages

Use `vm protect ID FIRST_PAGE COUNT ro` to make a range read-only. Use `rw` to restore write access. In the example above, the range starts at page zero and covers both pages containing the message. Run `vm pages ID` to see the read-only page numbers.

All pages start writable. Both fixed and additional pages can be protected. Every requested page must be backed or the permissions remain unchanged. A single read-only page blocks the entire load or unmap. Verification still reads the protected bytes. The shell can restore write access or close the handle at any time. These software checks apply only to stopped handles and do not configure hardware memory protection.

### Test virtual serial output

Use a fresh session with two unused file names. Replace 1 with the handle ID returned by `vm open`.

```text
vm create Demo 1 512 dynamic 8
vm open Demo
write serial baf803b04feeb04beef4
vm hex 1 0 serial
vm protect 1 0 1 ro
vm serial 1 0 10
vm close 1
```

Expect `Software x86 HLT, virtual COM1: OK`. The ten bytes select virtual COM1, send O and K, then halt the interpreter. The handle stays stopped.

`vm hex ID BYTE_OFFSET FILE` decodes pairs of hexadecimal digits from a guest text file. Supply 2 to 240 digits without spaces or a prefix. Decoding finishes before copying into writable pages. `vm serial ID BYTE_OFFSET BYTE_COUNT` reads 1 to 120 bytes from fully backed, read-only pages. Offsets and counts are decimal. Each new diagnostic starts with zeroed registers. A halt or interpreter error discards its state.

This diagnostic supports only 16-bit x86 `MOV DX, imm16`, `MOV AL, imm8`, `IN AL, DX`, `OUT DX, AL`, `NOP`, `TEST AL, imm8`, `CMP AL, imm8`, short relative jumps (`JMP`, `JZ`, `JNZ`) and `HLT`. Normal output on port 0x3F8 accepts up to 64 printable ASCII bytes. A clean halt within 256 instructions displays the captured text. Errors discard it. The interpreter has no access to physical ports, disks or other handles. It cannot boot an operating system.

### Initialize virtual COM1

The polling diagnostic accepts the seven register writes used by `boot/serial.rs`. In a fresh session, try the following example. It pauses after setting the low divisor byte, then finishes setup and prints `UP`.

~~~text
vm create Demo 1 512 dynamic 8
vm open Demo
write Uart BAF903B000EEBAFB03B080EEBAF803B001EEBAF903B000EE
append Uart BAFB03B003EEBAFA03B007EEBAFC03B003EEBAF803B055EEB050EEF4
vm hex 1 0 Uart
vm protect 1 0 1 ro
vm serial 1 0 52 9
vm resume 1
vm exits 1
vm close 1
~~~

Expect 247 instructions remaining at pause and a halt at offset 51 after 27 instructions. Each diagnostic starts with fresh register state.

- Line control at `0x3FB` accepts zero or 3, optionally with bit 7 set. While bit 7 is set, `0x3F8` and `0x3F9` read and write the low and high divisor bytes without touching input or output.
- With bit 7 clear, `0x3F8` transfers data and `0x3F9` accepts only zero to keep interrupts disabled.
- Write values 0 through 7 to `0x3FA`. Bit 0 enables FIFO status, bit 1 clears queued input and bit 2 leaves already captured output intact. Reads report no pending interrupt with `0x01` or `0xC1` when FIFO status is enabled.
- Modem control at `0x3FC` retains the low four bits and selects internal loopback with bit 4. Higher bits are rejected. Scratch at `0x3FF` stores one byte.

The diagnostic models register state only. It does not simulate baud timing, physical signals or interrupt delivery.

### Test virtual COM1 loopback

In a fresh session, run this 32-byte diagnostic. It sends the binary value `0xAE` through internal loopback, clears AL, then reads the byte back. A failed comparison reaches an unsupported opcode. A match switches back to normal mode and echoes the queued letter.

~~~text
vm create Demo 1 512 dynamic 8
vm open Demo
write Loop BAFC03B01EEEBAF803B0AEEEB000EC3CAE7401FFBAFC03B003EEBAF803ECEEF4
vm hex 1 0 Loop
vm sector 1 write 1 0
vm serial 1 disk 1 0 32 6
vm input 1 Z
vm resume 1 3
vm resume 1
vm exits 1
vm close 1
~~~

Expect only `Z` on virtual COM1 and a halt at offset 31 after 17 instructions. The first pause holds the binary byte. The second preserves the result of `CMP AL, imm8` for the conditional jump.

Loopback keeps keyboard input separate. The private receiver holds one byte, or 16 with FIFO enabled. An empty read returns zero. Poll line status bit 0 to distinguish an empty receiver from a received zero. A full receiver drops the newest byte and sets bit 1 until the next status read. Changing loopback or FIFO mode clears the internal receiver. A receive reset in loopback leaves keyboard input intact.

### Run a serial diagnostic from a saved disk

Use a fresh session on a persistent root with unused names. These commands place a ten-byte diagnostic at the end of sector 62, save the disk and close the handle.

~~~text
vm create Demo 1 512 dynamic 8
vm open Demo
write DiskTest BAF803B044EEB04BEEF4
vm hex 1 502 DiskTest
vm sector 1 write 62 0
vm media save attached 1 demoDisk compact
vm close 1
~~~

After a cold boot, run the following commands using the new handle ID.

~~~text
vm open Demo demoDisk
vm serial 1 disk 62 502 10 3
vm resume 1
vm exits 1
vm close 1
~~~

Expect a pause with 253 instructions remaining, then `Software x86 HLT, virtual COM1: DK`. The exit offset is relative to the selected bytes.

`vm serial ID disk LBA OFFSET COUNT [STEPS]` copies 1 to 120 bytes from a single attached sector into the interpreter. The offset starts at zero and the range must end by byte 511. This leaves guest memory and the disk untouched. Opening a disk never runs code automatically.

### Pause and resume the serial diagnostic

In the example above, replace the `vm serial` line with these commands.

```text
vm serial 1 0 10 3
vm handles
vm resume 1 2
vm resume 1
```

The first three instructions send O into the private buffer. The diagnostic pauses with 253 instructions left. Two more instructions buffer K. The final resume reaches HLT and prints OK once. Without a step count, a start or resume uses the remaining budget.

Use `vm serial ID BYTE_OFFSET BYTE_COUNT [STEPS]` or `vm resume ID [STEPS]` with 1 to 256 steps. A pause retains the instruction pointer, registers, code snapshot, pending output and unused budget. Each handle has its own session. The total limit stays at 256 instructions across all resumes.

While paused, you can inspect pages and verify memory. To start over or edit memory, use `vm stop ID` to discard the diagnostic and pending output while keeping the handle and its pages. Closing the handle or restarting the shell also discards the diagnostic. These commands control only the software interpreter.

### Send input to virtual COM1

Try this three-byte echo program in a fresh session. Use the ID from `vm open` if it differs from 1.

```text
vm create Demo 1 512 dynamic 8
vm open Demo
write echohex baf803eceeeceeeceef4
vm hex 1 0 echohex
vm protect 1 0 1 ro
vm serial 1 0 10
vm handles
vm input 1 A B
vm resume 1
vm close 1
```

Expect `serial-waiting remaining=255 queued=0` before input and `Software x86 HLT, virtual COM1: A B` after resume. Reading an empty queue pauses at the same instruction without spending another step. Each successful read consumes one byte and one step.

Use `vm input ID TEXT` while waiting or paused. It appends printable ASCII to that diagnostic's 64-byte queue. Spaces after the argument separator count as input. Enter submits the shell command without sending a newline. The shell echoes the command, so use test data. Requests that exceed the available space or contain unsupported bytes leave the queue unchanged. `vm handles` shows the queued count. Use `vm resume ID` to continue. Ending the diagnostic discards unread input.

### Poll virtual COM1

In a fresh live session, run this program to poll for one byte and echo it. Substitute the ID from `vm open` if needed.

```text
vm create Demo 1 512 dynamic 8
vm open Demo
write pollhex bafd03eca80174fbbaf803eceef4
vm hex 1 0 pollhex
vm protect 1 0 1 ro
vm serial 1 0 14 4
vm input 1 Q
vm resume 1
vm exits 1
vm close 1
```

The first four instructions select the read-only line status port 0x3FD, read it, test bit 0 and jump back to the read if no input is available. Expect a pause with 252 instructions left. After resume, the program sees bit 0 set, reads Q from 0x3F8 and echoes it. Expect `exit=halt offset=13 completed=11`.

A status read leaves the queue intact and costs one instruction. Bits 5 and 6 indicate space in the diagnostic output buffer. All other bits except bit 0 are clear. Without a step limit on the first command, the empty polling loop exhausts the 256-instruction budget before you can supply input.

### Inspect serial diagnostic exits

Run `vm exits` for the eight most recent software diagnostic exits across all handles, newest first. Use `vm exits 1` to filter that history by handle ID, even after closing handle 1. For the OK program above a successful run produces the following record.

```text
handle 1 exit=halt offset=9 completed=6
```

The offset is the zero-based byte position of the last attempted instruction relative to the start of the diagnostic. A truncated instruction points to its first byte. The completed count includes a successful HLT and excludes a faulting instruction or a read that was still waiting. An instruction-limit exit reports the last completed instruction.

A pause, an input wait or a rejected start adds no entry. Ending a paused session records `stop`, `close` or `shell-reset`. Fault reasons include `fetch`, `opcode`, `port`, `nonprintable`, `output-full` and `limit`. The history retains no filenames, code, registers or console data. It survives shell restart in RAM and clears on reboot.

### Check virtualization features

Run `vm caps` in a live or persistent shell. The report describes the CPU presented to ms5linux. Inside VirtualBox, the physical CPU may support features the outer VM hides. If both VMX and SVM are absent, check whether the host firmware and outer hypervisor expose virtualization. You can still create, edit and budget offline plans.

The report distinguishes exposed AMD nested paging (NPT), a missing NPT bit and an unavailable feature leaf. It leaves Intel EPT and firmware enablement unchecked. Even when extensions are visible, native VM execution is unavailable in this build.

### Check a VM resource budget

Use `vm budget VCPUS RAM_MiB VDI_MiB [NAME ...]` to compare saved plans with limits you choose. Omit names to count all valid plans as if they ran together. Supply one or more names to check just those plans. Tab completes the subcommand and saved plan names.

Try this in a fresh live session.

```text
vm create Lab 2 1024 install 65536
vm create Thin 1 512 dynamic 8
vm budget 3 1536 5
vm budget 2 1024 5 Thin
```

Together the plans use exactly three virtual CPUs and 1,536 MiB of RAM. The initial VDI files fit the 5 MiB disk budget exactly. Fully allocated they would require 65,548 MiB, leaving a shortfall of 65,543 MiB. Thin alone needs 2 MiB initially and 10 MiB at full growth.

Each line reports the requirement and either the amount remaining or the shortfall. Both disk estimates use the same budget independently. Enter decimal limits from 0 through 4294967295 without leading zeros. Zero is useful for seeing the entire requirement as a shortfall.

The aggregate skips ordinary files and invalid records. A named check rejects the entire request for a missing, invalid or repeated plan. Names are case-sensitive. Checking leaves the filesystem unchanged. Estimates assume a new VDI per plan and exclude ISO files, host overhead and other workloads. The guest cannot inspect host capacity, reserve resources or start a VM. Check actual host limits before [importing a plan](#guest-vm-plans).

### Include host and video memory

Run `vm fit 3 2816 5 Lab Thin` to compare the same two plans with 2,816 MiB available before reserves. The guest shows 1,536 MiB for the VMs, 256 MiB for video and 1,024 MiB for the host. This fits exactly. With 2,815 MiB the shortfall is 1 MiB.

Use `vm fit VCPUS AVAILABLE_RAM_MiB VDI_MiB [NAME ...]` for this calculation. Each VM, including a diskless one, adds 128 MiB for video. The group shares a single host reserve. An empty group needs zero memory. Use `vm budget` when you already subtracted those reserves. Both commands use the same CPU, disk and name rules.

### Compare selected plans on the host

For example, run `vm budget 3 1536 5 Lab Thin` in a persistent guest with both plans saved. Shut down and release the working VDI. Check the same group on the host with the following command.

```text
python tools/machine.py guest-plans build/working.vdi --select Lab --select Thin
```

Repeat `--select` for each exact filename. For a name beginning with a dash, use `--select=-name`. The report covers only those plans, including conflicts within the selection and with the registry. An unknown, malformed or repeated selection fails the request. Without selectors the report covers all valid plans and lists malformed records separately.

Read `budget` for simultaneous demand. Each resource reports `required`, `available`, `remaining` and `shortfall`. CPU capacity uses the logical CPUs available to the manager. RAM uses currently available memory after leaving 1 GiB for the host and 128 MiB per VM for video. Compare `ram_mib` with `vm budget` and `total_ram_mib` with `vm fit`. The latter includes any shortage in the reserves themselves. The initial and maximum VDI lengths each use the same free-space sample from the registry volume. Divide byte counts by 1,048,576 to compare with guest MiB estimates.

A zero shortfall does not guarantee that all imports will succeed. Review individual `issues` and `name_conflicts` too. The report includes blocked plans in the totals. Resource availability can change, and discovery reserves nothing.

### Create a VM plan with the keyboard

Run `vm wizard Lab`. Use Up and Down or press a number to preview a preset.

1. Live boots from ISO with two CPUs, 2 GiB RAM and no disk.
2. Dynamic uses two CPUs, 4 GiB RAM and a growable 64 GiB disk.
3. Fixed uses four CPUs, 8 GiB RAM and a preallocated 64 GiB disk.
4. Install uses two CPUs, 4 GiB RAM and a 64 GiB target, with ISO first.

Use **C** to cycle through 1, 2, 4, 8 and 16 CPUs. **M** cycles RAM from
512 MiB to 32 GiB in powers of two. For dynamic and fixed disks, **D**
cycles capacity from 8 to 256 GiB in powers of two. Each control wraps
to its smallest value. Picking any preset again resets all three controls.

The VDI line estimates initial and maximum file size in MiB, including
the header and map. A dynamic disk starts small. A fixed disk starts at
its maximum. Use `vm fit` to check a saved plan against host limits.

Press Enter to save the selected plan or Esc (Ctrl-G over serial) to cancel.
Run `vm show Lab` to review it. Saving only creates a text record. It allocates
no disk and starts no VM. The live ISO loses the plan at shutdown. For host
import, use the writable guest VDI and shut it down after saving.

### Browse saved VM plans

Run `vm registry`. The browser lists valid saved plans in file slot order,
five per page. Use Up and Down to select a plan or Left and Right to move
five places. Home and End jump to the first and last plans.

- Press Enter to print settings and VDI estimates and return to the prompt.
- Press O to open a stopped handle using the selected settings. This has
  the same effect as `vm open NAME` without an archive. It starts no guest.
  Check `vm handles` and release the handle with `vm close ID`.
- Press A for matching disks in the current snapshot or P for the previous
  snapshot. Both use the selected plan's current settings. Use Up and
  Down to check its name, capacity and nonzero sector count. Press Enter
  to open a private RAM copy with a stopped handle. Changes to this copy
  leave the saved archive intact.
- Press Esc or Ctrl-G to leave without opening a handle.

For example, on a fresh boot run `vm create Lab 2 2048 dynamic 8`,
`vm media create 8`, `vm media save 1 demo` and `vm registry`. Press A,
check that `demo` appears, then press Enter. Check `vm sector 1` and
release the handle with `vm close 1`.

The picker shows the filesystem generation and only lists valid archives
of the required size. For P it compares the selected disk with the
same name in the current snapshot. The count measures changed logical
sectors, including writes and clears. It also reports when the current
file is absent, invalid or a different capacity. The previous disk
can still be opened in those cases. This is equivalent to
`vm open NAME ARCHIVE previous`. Opening a copy leaves both snapshots
alone. The next filesystem write replaces the previous snapshot.

Use `vm audit` to find malformed records and host name conflicts. Use
`vm wizard Lab` to add a plan when the registry is empty.

### Guest VM plans

For a diskless session, save `vm create Demo 1 1024 live 0` on a writable guest volume. Shut down and review the import on the host.

~~~powershell
python tools/machine.py import-profile build/working.vdi Demo --iso build/ms5linux-x86_64.iso
~~~

Repeat with `--confirm TOKEN` using the reviewed token. To create the equivalent profile directly, use `python tools/machine.py create Demo --cpus 1 --ram-mib 1024 --diskless --iso build/ms5linux-x86_64.iso`. Choose one route per name.

The zero is required. CPU and RAM count toward budgets, while all three VDI estimates are zero. The host supplies the ISO and checks its digest. No disk is created or attached. The ms5linux live ISO discards RAM files on shutdown. An external hypervisor is still required.


Boot a disposable writable copy of the developer VDI, here called build/working.vdi. At the ms5linux prompt try the following commands.

```text
vm
vm plan Lab 1 512 dynamic 4
vm create Lab 1 512 dynamic 4
vm plan Lab 2 1024 install 65536
cat Lab
vm update Lab 2 1024 install 65536
vm list
vm space
vm show Lab
cat Lab
shutdown
```

For a new or changed plan, read the projected totals before saving. They include the proposed machine and every other valid saved plan. The installer example alone needs 2 vCPUs, 2,176 MiB of RAM including reserves and a VDI that starts at 3 MiB and can grow to 65,538 MiB. The preview flags other valid plans whose names differ only by case. Choose a distinct name for host import. If the file table is full you can still preview a new plan and update an existing one.

Creation requires an unused filename and a free file slot. On a saved plan, `vm plan` displays the current and proposed settings, including the boot order. Stop here to cancel. The first `cat Lab` still shows `MS5VM001 1 512 dynamic 4`.

Use `vm update` with all four settings to change an existing valid plan. It reuses the file slot even when all 32 are occupied. The second `cat Lab` shows `MS5VM001 2 1024 install 65536`. Missing files, invalid records and invalid settings are rejected. Repeating identical settings skips the snapshot write. Editing a plan leaves any previously imported host VM and its disks alone. The usual copy, rename and removal commands apply. Plans in RAM on live or recovery media disappear at shutdown. The shell cannot allocate host disks or run virtual machines.

Use `vm space` to total the valid plans saved in the current filesystem. Previews, invalid records and ordinary text files do not count. Each copy of a valid plan counts separately. The guest displays three estimates in MiB, both for individual plans and the total.

- `virtual` is the requested guest disk capacity.
- `initial` includes 2 MiB per VDI for its header and block map. A blank dynamic disk needs only this metadata. A fixed disk adds its full capacity. An installer disk adds one MiB for the block containing the preparation marker.
- `maximum` is the fully allocated VDI file length including metadata. For Lab the estimate is `virtual=65536 initial=3 maximum=65538` before installation.

These estimates assume one new VDI per plan. They exclude ISO files, registry data and filesystem overhead. The guest cannot measure or reserve host storage. Use [managed disk space](#managed-disk-space) on the host for actual disks.

Names use 1 to 16 ASCII letters, digits, dots, underscores or hyphens, excluding `.` and `..`. After the name supply 1 to 256 virtual CPUs, 512 to 1048576 MiB RAM, a mode and 1 to 262144 MiB disk capacity. Use decimal integers without leading zeros and single spaces. Modes `fixed` and `dynamic` request a new blank boot disk. Mode `install` requires 65536 MiB and uses the installation preset below. Host limits still apply.

### Audit saved VM plans

Run `vm audit` before shutting down. It checks the current file table without changing either snapshot or any open handle. Ordinary files are ignored. A file that starts with `MS5VM001 ` but fails the plan decoder appears under `Invalid VM plan`. Use `cat NAME` to inspect it.

The guest accepts distinct filenames such as `Lab` and `lab`. The host registry compares display names without regard to case. With those two valid plans and a malformed plan named `Broken`, expect the following lines.

~~~text
Invalid VM plan: Broken
Host name conflict: Lab lab
VM audit valid=2 invalid=1 name-conflict groups=1
~~~

The valid count includes every member of a conflicting group. The final count measures groups, so adding `LAB` to this example still yields one group. Use a different host name on import to keep both plans. The audit cannot check existing host registrations, media or available resources.

Once the guest is powered off and the disk released, discover its plans on the host.

```text
python tools/machine.py guest-plans build/working.vdi
```

The manager reads the newest valid snapshot once. It lists valid plans by filename and reports malformed records starting with `MS5VM001 ` under `rejected`. Other files stay out of the report. Each plan's `issues` covers registered names, configured CPU and RAM limits, free storage for that disk and installer availability where required. The RAM limit uses total host memory less the host and video reserves. Launch checks use available memory separately.

For the unfiltered report compare `totals` with `vm space` after converting bytes to MiB. Totals include every valid plan, even blocked ones. For multiple imports, check `initial_shortfall_bytes` for the extra free space needed for all initial images and `name_conflicts` for guest names that differ only in case. Use distinct host names for conflicting plans. Storage estimates assume a new disk per plan. Estimates exclude filesystem overhead. Discovery reserves no resources and creates no profiles or disks.

Select a plan by name and run the first command below. Review the source generation, settings and media. To proceed, replace TOKEN in the second command with the returned confirmation value.

```text
python tools/machine.py import-profile build/working.vdi Lab
python tools/machine.py import-profile build/working.vdi Lab --confirm TOKEN
```

For a name starting with a hyphen, put any confirmation option immediately after `import-profile` and use `--` before the disk path.

The manager locks the source, reads the newest valid snapshot and validates the record independently. The review token binds the registry location, source path and UUID, generation, filename, record, ISO metadata, boot order and devices. It confirms a review and grants no permissions. The host chooses media paths. Review reserves no disk or machine ID. By default confirmation creates a separate disk and a stopped profile with networking and shared folders disabled. The source stays unchanged.

#### Select a boot ISO during import

For a fixed or dynamic plan, use `--iso` to attach a read-only ISO from the host. With an ISO attached, the default boot order is ISO then disk. Use `--boot-first disk` to reverse it. Without an ISO the disk boots first. The guest record supplies no host paths. Installer plans always select the built installer ISO first.

For example, import a fixed plan named Copy with a new disk and the live ISO. Review the absolute ISO path, SHA-256 and boot order before replacing TOKEN.

```text
python tools/machine.py import-profile build/working.vdi Copy --host-name Live --iso build/ms5linux-x86_64.iso --boot-first iso
python tools/machine.py import-profile build/working.vdi Copy --host-name Live --iso build/ms5linux-x86_64.iso --boot-first iso --confirm TOKEN
python tools/machine.py check Live
```

Changing the ISO path, its contents or the resulting order requires a new review. The manager checks the ISO 9660 descriptor and digest. Bootability still depends on the image and external host. You can combine `--iso` with `--disk-id`. Only the ISO is read-only, so use a disposable disk when testing unfamiliar media. After shutdown, use `python tools/machine.py configure Live --eject` to remove the ISO attachment.

#### Reuse a disk or change the host name

Use `--host-name` to avoid an existing name without editing the guest file. For a fixed or dynamic plan, use `--disk-id` to attach a detached VDI from this registry with the same format and capacity. Either option works independently. For example, given a fixed 128 MiB plan named Copy, select a matching UUID from `disks` and repeat the same options at confirmation.

```text
python tools/machine.py disks
python tools/machine.py import-profile build/working.vdi Copy --host-name Reattached --disk-id UUID
python tools/machine.py import-profile build/working.vdi Copy --host-name Reattached --disk-id UUID --confirm TOKEN
```

Check the host name and the path, UUID and SHA-256 under `reuse`. Review and confirmation each read the full VDI file, which may take time on large disks. Any change to the selected name, disk or contents requires a new review. Imports create a new profile. With `--disk-id` the manager attaches the existing disk directly, so later guest writes affect it. Clone first if you need an independent copy. The plan source and prepared installer targets cannot be reused. Installer plans always get fresh targets.

### Installation and recovery presets

Run tools/build.py first and use a trusted local build. For a disposable installation, the following preset checks the installer ISO and plan against the build manifest. It stages a new dynamic 64 GiB VDI with one allocated block and a preparation marker. Initial host usage is 3 MiB. Review creates no target ID. Creation prints the actual ID in disk.target_id.

~~~powershell
python tools/machine.py create Work --install-ms5 --review
python tools/machine.py create Work --install-ms5
python tools/machine.py check Work
~~~

To boot on the external VirtualBox test host, use the saved CPU and RAM values. Attach disk.path at SATA port zero and iso.path at port one and follow the [installer confirmation procedure](#experimental-installer-iso). Compare the displayed ID with the saved target ID. Power off and remove the DVD from VirtualBox after installation. Close the external VM before changing the profile.

~~~powershell
python tools/machine.py configure Work --eject
python tools/machine.py check Work
~~~

The check command reads sector zero. A pending preset accepts the original marker or the exact final protective MBR from its installation plan. Other contents stop verification. This checks the publication step only. Ejecting after successful installation saves the disk-only boot order and clears the consumed target ID. The show command displays the last saved metadata without checking media.

#### Resume on an independent clone

Power off the interrupted guest and release its disk. Keep the original VDI and matching build. Use the [read-only inspection](#inspect-an-interrupted-installation) first. Continue only for `resumable` and check the source ID against your original installation records. Replace SOURCE_ID with that 16-character ID and use the actual source path.

~~~powershell
python tools/prepare_target.py --inspect build/target.vdi
python tools/machine.py create Resume --resume-from build/target.vdi SOURCE_ID --review
python tools/machine.py create Resume --resume-from build/target.vdi SOURCE_ID
python tools/machine.py check Resume
~~~

Review reports the interrupted disk UUID, source target ID, matching and missing sector counts in `clone_source`, plus the planned dynamic disk allocation. It saves nothing. Creation rechecks the ID, marker, plan and media under the source lock. It copies all nonzero blocks, including bytes outside the installation plan. Only the clone's preparation marker changes. This gives the clone its own target ID and a new VDI UUID. Use a trusted source. The check covers planned sectors only.

Attach **only the new disk** and the saved installer ISO in the external VM. Confirm the **new** `disk.target_id` printed by creation. After installation, power off, remove the DVD, then run `python tools/machine.py configure Resume --eject` and `python tools/machine.py check Resume`. Boot the copy and verify it before deciding what to do with the original. The manager refuses blank prepared targets, conflicts, completed installations and mismatched IDs. It cannot reconstruct torn sectors.

#### Recover an installed disk

To inspect an installed 64 GiB disk, power off the source VM and make a backup. Replace the example source path with the installed disk.path. The manager validates the snapshots and offers a disposable clone for the [recovery ISO](#recovery-iso).

~~~powershell
python tools/machine.py create Inspect --recover-from build/test-target.vdi --review
python tools/machine.py create Inspect --recover-from build/test-target.vdi
python tools/machine.py check Inspect
~~~

Review shows the source UUID, GPT status, generations and expected clone allocation. Creation locks the source for reading, copies all nonzero blocks to an independent dynamic VDI and verifies the copy before publishing the profile. Only attach the new Inspect disk.path to the recovery VM. The original stays detached. Each preset selects its own read-only ISO and puts it first. Neither accepts a custom ISO, a second disk option or disk-first boot at creation. Use the ordinary create command for custom media.

### Custom media

The next example attaches the experimental live ISO. The manager reads the primary descriptor signature and stores the ISO path and SHA-256 digest. This checks media identity only. The separate VirtualBox test verifies booting the generated live image.

~~~powershell
python tools/machine.py configure Installer --iso build/ms5linux-x86_64.iso --boot-first iso --review
python tools/machine.py configure Installer --iso build/ms5linux-x86_64.iso --boot-first iso
python tools/machine.py configure Installer --eject --boot-first disk
python tools/machine.py configure Installer --detach-disk
python tools/machine.py unregister Installer
~~~

The manager accepts 1 through the host's logical CPU count and at least 512 MiB guest RAM. This prototype reserves 1024 MiB for the host plus video memory. Saving compares against total RAM. The check command uses currently available RAM, verifies the disk ID and geometry, rehashes attached optical media and reports execution_available as false. Use --cpus and --ram-mib to adjust the request. A successful check reserves no resources. The registry records attachments rather than tracking other applications that might open the media later.

A registry lock serializes updates. The tool stages and verifies new disks, records their identity in the registry, publishes the disk without overwriting an existing file and saves the new machine profile last. After an interrupted operation, [check the inventory](#interrupted-profile-changes) before retrying. Detaching, ejecting and unregistering never delete media. A missing disk can be disassociated by unregistering its profile. Registry updates rewrite the machine list. Optical verification reads the entire ISO. Physical host restart and power-loss durability remain unqualified.

The external profile smoke test boots disposable fixed and dynamic clones with 1024 MiB profiles. It reopens the registry in fresh processes and passes the recorded CPU count, RAM and disk to the VirtualBox test harness. Compare machine-write.log and machine-restart.log for the fixed disk marker. The dynamic disk first reads that marker in clone-write.log and retains a different value in clone-restart.log. The 128 MiB guest occupied 130 MiB fixed and 7 MiB dynamic in clone-media.log. The same test imports Lab from the fixed disk, installs on a fresh target and verifies a persistent marker on two disk-only boots. See import-install.log, import-write.log, import-restart.log and import-media.log. The production manager has no VirtualBox dependency. The recovery drill also creates, saves and checks installation and recovery presets in separate CLI processes. See preset.log for the actual target ID, VDI UUID and RAM used. If the host cannot spare the default 4096 MiB plus headroom, run python tools/rescue_smoke.py --ram-mib 2048 for the smaller test profile. The removal drill also supports --ram-mib 1024 for a smaller test guest. Check preset.log for the tested value.

### Managed disk inventory and removal

Run `python tools/machine.py disks` to list VDIs created by this version of the manager. Use the same registry directory for all commands. The inventory reports disk UUID, path, format, virtual capacity, current file size and attached profiles. A missing, busy, replaced or invalid disk appears as unavailable. Each disk is checked under its own lock. A disk may be readable and still attached to a stopped machine.

Unregistering a profile preserves its media. To reuse a detached disk, substitute the disk UUID from the inventory for DISK_UUID. The VM ID identifies a different object.

~~~powershell
python tools/machine.py disks
python tools/machine.py create Reopened --disk-id DISK_UUID --review
python tools/machine.py create Reopened --disk-id DISK_UUID
python tools/machine.py check Reopened
python tools/machine.py unregister Reopened
~~~

Use `configure NAME --disk-id DISK_UUID` to attach a disk to an existing stopped profile. Attaching the same registered disk twice is refused. New disks use the reserved ms5-managed- filename prefix and an entry in the version 1 registry's optional managed_disks map. Existing profiles continue to work. External attachments and disks created before the inventory was added remain outside manager deletion. Keep the registry private and use one manager per directory.

**Permanent removal is separate and irreversible.** Back up any needed files. Power off the VM and release the disk in any external hypervisor first. The Windows manager checks its own registry and open handles. It cannot discover references held only in external configuration files. Use this prototype only on disposable media.

1. Run `python tools/machine.py delete-disk DISK_UUID`. Review the full path, virtual capacity, occupied bytes and disk UUID. Stop here to cancel. The preview leaves the disk intact.
2. Only if you intend to remove that disk, run `python tools/machine.py delete-disk DISK_UUID --confirm TOKEN` with the exact confirmation value from the preview.
3. Check the returned deleted field and run `python tools/machine.py disks` again. Unrelated files and installation media remain intact.

Each pass holds the registry lock and opens the VDI exclusively. It rejects references, hard links, an occupied journal and unexpected file identity, format, UUID or capacity. It hashes the entire host file and binds the preview to its contents, path, identity and modification time. This takes time proportional to the file size. The token is a confirmation aid for the current user. The Windows implementation marks the checked file handle for deletion before closing it. There is no fallback that unlinks by filename. Other platforms refuse deletion. Independent review, external hypervisor integration and power-loss qualification remain open.

### Managed disk space

Use a UUID from `disks` to inspect a stopped managed disk. The default report reads the disk metadata and checks the registered identity. Installer targets also require a sector-zero check. Add `--scan` to estimate a new dynamic clone while keeping the source.

~~~powershell
python tools/machine.py disks
python tools/machine.py disk-space DISK_UUID
python tools/machine.py disk-space DISK_UUID --scan
~~~

- `capacity_bytes` is guest capacity. `file_bytes` is the current VDI length, including the 2 MiB header and map. `host_allocated_bytes` reports space allocated to the locked file using [FileStandardInfo](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_standard_info) on Windows or 512-byte allocation units from st_blocks where available. Unknown allocation appears as null. Shared or compressed storage can affect how much space deletion frees.
- `remaining_growth_bytes` is the additional VDI length if all unmapped blocks become allocated. Fixed images have zero remaining growth. `growth_shortfall_bytes` reports how much that increase exceeds `host_free_bytes` at inspection time.
- A scan reads each mapped block and counts all-zero blocks in `mapped_zero_blocks`. `dynamic_clone_bytes` includes metadata and one MiB per nonzero block. `clone_shortfall_bytes` compares that full copy size with free space on the registry volume. No source blocks are released.

A scan can hold the registry and file locks for a long time on a large fixed disk. Both shortfalls are estimates based on file lengths. Leave room for filesystem overhead, other writes and registry updates. Inspection reserves no space. Resolve pending writes before scanning.

### Recover an interrupted managed disk write

Run `python tools/machine.py disks` with external VMs stopped. A valid pending write from the [offline disk editor](#offline-disk-editor) appears as `recovery_required` with its sector number. The allocated block count describes the last committed map and the file length includes any partial allocation. Normal profile checks and cloning remain blocked. An invalid journal or unexpected disk identity reports `unavailable`. Preserve that disk for inspection.

~~~powershell
python tools/machine.py recover-disk DISK_UUID
python tools/machine.py recover-disk DISK_UUID --confirm TOKEN
python tools/machine.py disks
~~~

Review the path, capacity, attached profiles and pending sector before substituting the returned confirmation token. Stop after preview to leave the disk untouched. The manager checks both detached disks and disks attached to stopped profiles. It refuses extra hard links, lock conflicts and unregistered disks. Each pass validates the journal and original disk geometry under an exclusive file lock and hashes the entire pending VDI. Neither pass prints the sector contents.

Confirmation replays the recorded 512-byte write in place. It can complete a write whose original caller never received success. If storage fills, restore free space, inspect again and use the new preview. A clean disk needs no replay and returns no token. Recheck the profile before launch. This operation covers the host editor's redo record only. Guest filesystem recovery and arbitrary writes made by an external hypervisor are outside its scope.

### Interrupted profile changes

After a manager process stops unexpectedly, run `python tools/machine.py disks` with the same registry directory. The next manager command reconciles pending changes under the registry lock before using the profiles. This can update machines.json even when you request a listing. Recovery itself never writes, moves or deletes a VDI.

- **Creation.** If publication finished before the profile was saved, the disk appears detached. Inspect the UUID and capacity, then use `create NAME --disk-id DISK_UUID` to reuse it. If the verified VDI was still in staging when the process stopped, the manager can register it in place. Look for recovered_from_staging in the disks output. Keep the reported .ms5-stage- directory with the registry. It now holds the working disk. A different file at the intended final path is left alone.
- **Confirmed removal.** If the disk is absent, the manager clears only the pending inventory entry. If the disk survived, it stays registered. Review again before any removal. A replacement at the same path remains untouched and shows as unavailable. The manager never retries deletion automatically.
- **Unresolved state.** A malformed pending record or a reference to the pending disk blocks the operation. Preserve the registry and media for inspection. Missing disks without a pending operation remain in the inventory.

The optional version 1 pending_disk field identifies one create or remove operation by disk UUID. For new disks, the manager also records a private folder name and SHA-256 digest after the staged VDI passes verification. This requires an additional read of the host file. On restart, if the intended path lacks the expected file, the manager checks only the recorded staging location. It requires a direct child directory without symlink or junction redirection, an exclusive lock, one file link, a valid VDI with no pending writes, matching host file identity, disk UUID, geometry and a matching digest. A lock conflict or validation failure leaves the registry unchanged. Preserve the file and registry for inspection. A failed registry write can be retried by reopening the manager.

Normal registry opens never scan for unknown stages or clean them up. If neither file exists, the pending inventory entry is dropped. A crash before the staging details were saved can leave private temporary files that cannot be attributed reliably. Older records without a staging fingerprint also cannot recover an unpublished disk. Empty folders may remain after confirmed removal.

Registry writes use a flushed temporary file and atomic replacement. Removal records a new confirmation epoch before requesting handle disposition. If this first write fails the manager leaves the disk untouched. A failure saving the final state leaves the pending operation for the next open. These guarantees cover the tested process exits on the Windows host. Physical power loss and mixed-version clients remain unqualified.

### Copy an unregistered staged disk

If creation stopped before the manager saved its intent, run these commands against the same private registry. Replace FOLDER with the direct folder name printed by `staging`. Replace TOKEN with the confirmation value from the review.

~~~text
python tools/machine.py staging
python tools/machine.py salvage-disk FOLDER
python tools/machine.py salvage-disk FOLDER --confirm TOKEN
python tools/machine.py disks
~~~

Discovery lists unregistered staging folders without reading VDI contents. Review requires a regular VDI with the expected managed name. If the editor stopped during cleanup, the review also reports `scratch_folder`. The folder must be empty or contain only `disk.tmp` pointing to that same VDI. In the latter case `scratch_link` is true. Any other hard link blocks recovery. A scratch file alone is never eligible, even if the write appears complete. It locks and validates the VDI, checks for conflicting registrations and reports source identity, SHA-256, format, capacity and estimated copy size. The original creation fingerprint is unavailable. A valid VDI can still contain incomplete or unrelated guest data. Only copy a stage you recognize. Stop after review to cancel.

Confirmation checks the reviewed source again, then creates a detached disk of the same format with a new UUID. Attach that UUID with `--disk-id`. The manager leaves the staged file in place, so it still appears in `staging`. Repeating confirmation can make another copy. This operation restores disk contents only. Recreate VM settings separately. Leave both names intact during review and confirmation. Keep incomplete scratch files, redirected folders, unexpected links and damaged images aside for inspection.

## Offline disk editor

Run these examples from the repository root after building. Use unused names in a trusted local directory with hard-link support. Power off and close the source disk first. Keep the original separate from test machines.

~~~powershell
python tools/vdi.py create build/blank.vdi 64
python tools/vdi.py create build/allocated.vdi 64 --fixed
python tools/vdi.py inspect build/ms5linux-x86_64.vdi
python tools/vdi.py inspect build/allocated.vdi --scan
python tools/vdi.py validate build/ms5linux-x86_64.vdi
python tools/vdi.py clone build/ms5linux-x86_64.vdi build/working.vdi
python tools/vdi.py clone build/ms5linux-x86_64.vdi build/fixed-boot.vdi --fixed
~~~

Creation takes a whole number of MiB. New disks contain zeros and have no partitions. Cloning preserves allocation type by default and gives the copy fresh disk and modification IDs. Use --fixed to materialize all blocks. A bootable source yields a bootable clone. The tool never registers media or starts a VM.

Inspect and validate both check the container and report JSON. capacity_bytes counts guest bytes, allocated_blocks counts mapped MiB blocks, and file_bytes includes two MiB of metadata. Host compression and filesystem allocation can change physical usage. Validation covers structure, not guest filesystems or data integrity. A failed command returns a nonzero status.

Plain `inspect` reads only metadata. It reports host allocation in `host_allocated_bytes` (null when unavailable), remaining file growth and available space on the source volume. Both `free_blocks` and `explicit_zero_blocks` count unmapped MiB blocks that read as zeros. The first counts free map entries and the second counts explicit zero entries.

Add `--scan` to read every mapped block under the disk lock. The report separates `mapped_zero_blocks` from `nonzero_blocks`. For the empty fixed 64 MiB example, a dynamic copy requires 2 MiB of metadata and saves 64 MiB of file length. `compact_savings_bytes` measures the difference in file lengths. Physical savings depend on the host filesystem. The scan creates no copy and checks clone space on the source volume. Use `clone SOURCE TARGET --dynamic --review` to check another destination. A pending sector write prevents scanning. Plain inspection still identifies the sector for recovery.

The builder, migration tool, extension writer and editor share tools/vdi.py using the existing Python standard library. This implementation accepts standalone VDI 1.1 images with a 400-byte header, 512-byte sectors, 1 MiB blocks, a map at 1 MiB and data at 2 MiB. A single map limits capacity to 256 GiB. Unsupported layouts, parent references, duplicate or missing slots and inconsistent lengths fail before copying. The reader treats free and explicit zero entries as zero-filled blocks.

On Windows the editor opens an existing regular file without sharing and verifies its identity. POSIX locks are advisory. Use a stopped image on a trusted host. The editor stages output on the destination filesystem, flushes it, validates the map and compares each mapped block against the source before publishing with a no-overwrite hard link. Only the build command may replace its own generated image. Work scales with map size and allocated bytes, with one block at a time per stream. Fixed creation writes and verifies the entire capacity. Allow space for the full file.

An interrupted command can leave a private .ms5-vdi- staging directory. Preserve the source and validate any published output before use. The tool has no automatic cleanup after process termination or guest UI. Host power-loss durability of directory changes remains unqualified.

### Preview and compact a standalone VDI

Power off the source and release it from other editors. Use the fixed copy from the preceding example and an unused destination path.

~~~powershell
python tools/vdi.py clone build/fixed-boot.vdi build/compact.vdi --dynamic --review
python tools/vdi.py clone build/fixed-boot.vdi build/compact.vdi --dynamic
python tools/vdi.py compare build/fixed-boot.vdi build/compact.vdi
~~~

Review reports the planned format, capacity, mapped block count, VDI length (`file_bytes`), free bytes on the destination filesystem and any `shortfall_bytes`. It creates no output and reserves no space. The clone command checks again and refuses an existing target or a shortfall. Filesystem overhead and concurrent writes can still cause a later failure.

Use `--dynamic` to scan mapped blocks and omit those containing only zeros. This works on both fixed and dynamic sources. It preserves guest-visible bytes and capacity. It cannot reclaim deleted file contents that still contain nonzero bytes. Use `--fixed` to write all blocks. Omit both options to keep the source allocation type and mapped zero blocks. All three modes accept `--review`. Expect `equal` true and `same_uuid` false before booting the copy.

### Grow a disk while cloning

Use `--size-mib` with `vdi.py clone`, `machine.py clone-disk` or `machine.py clone-profile` to set the **total** capacity of the new disk. For example, grow a 64 MiB standalone data disk to 128 MiB.

~~~powershell
python tools/vdi.py clone build/data.vdi build/larger.vdi --size-mib 128 --dynamic --review
python tools/vdi.py clone build/data.vdi build/larger.vdi --size-mib 128 --dynamic
~~~

The source stays unchanged. New sectors read as zero. Dynamic disks leave the added space unmapped. Fixed disks require space for the entire new capacity. Omit the option to keep the original size. Shrinking, growing prepared installer targets and capacities above 262144 MiB are refused.

This changes only the virtual disk capacity. Partitions and filesystems retain their original sizes. A GPT backup header remains at its original sector. Use the guest's partitioning tools to relocate it before using the extra space. Keep the specified disk size for ms5linux installation and recovery. Before editing the copy, [verify the expanded disk](#verify-an-expanded-disk).

### Compare stopped virtual disks

Power off both machines and release the disk files. Compare two distinct standalone files of the same virtual capacity. The second example uses the UUIDs from `python tools/machine.py disks` for two disks in one registry.

~~~powershell
python tools/vdi.py compare build/ms5linux-x86_64.vdi build/fixed-boot.vdi
python tools/machine.py compare-disks SOURCE_UUID CLONE_UUID
~~~

Read the JSON field `equal` to check guest-visible contents. A successful comparison returns status zero even when differences exist. For a fresh independent clone, expect `equal` to be true and `same_uuid` to be false. Fixed and dynamic allocation, physical block order and explicit zero blocks can differ without changing guest data. Matching UUIDs alone say nothing about content.

`changed_sectors` counts differing 512-byte sectors. The first 16 contiguous ranges appear in logical order, each with a zero-based `first_sector` and a `sector_count`. `range_count` and `omitted_ranges` include differences beyond the display limit. No sector payload is printed. A comparison reads both disks under exclusive locks and rejects invalid containers and pending journal writes. By default it also rejects unequal capacities. It never replays a journal or writes to either image.

### Verify an expanded disk

Put the original first and the larger copy second. Run this check before resizing partitions or writing to the copy. Use paths for standalone disks or managed UUIDs for disks in one registry.

~~~powershell
python tools/vdi.py compare build/data.vdi build/larger.vdi --verify-growth
python tools/machine.py compare-disks SOURCE_UUID LARGER_UUID --verify-growth
~~~

Check `growth_verified` in the JSON result. It is true only when the disk UUIDs differ, the original sectors match and every added sector reads as zero. The command requires a strictly larger second disk, so `equal` is always false in this mode. A completed scan exits successfully even when verification fails.

- `changed_original_sectors` counts differences inside the original capacity.
- `added_sectors` gives the size of the extension in 512-byte sectors. `nonzero_added_sectors` counts sectors containing any nonzero byte there.
- `changed_sectors` sums both kinds of differences. A single reported range can cross the original end of disk.

The check compares current contents and identifiers. It cannot establish which tool created the copy.

### Journaled sector writes

Use a stopped, disposable image on a trusted local filesystem. Sector numbers start at zero. Each command replaces one 512-byte sector in place. Picking the wrong sector can destroy a filesystem. Keep the pristine build separate. This PowerShell example uses the empty dynamic disk created above.

~~~powershell
$payload = '4d5335' + ('00' * 509)
python tools/vdi.py write-sector build/blank.vdi 2048 $payload
python tools/vdi.py read-sector build/blank.vdi 2048
python tools/vdi.py inspect build/blank.vdi
~~~

Read returns hexadecimal bytes. The first write above allocates one MiB, taking the file from two to three MiB. Other sectors in the new block read as zeros. Overwriting an allocated sector preserves its block mapping and file length. Each operation holds the exclusive file lock, scans the map and transfers at most one MiB of guest data per pass. Four host flushes per write favor recovery over throughput. This path is for offline edits. There is no running VM backend yet.

The ms5linux profile reserves 1024 bytes at offset 4096 inside the unused header padding. A write flushes a checksummed MS5REDO1 record containing the sector, new bytes, prior allocation state, modification IDs and a digest of the prior metadata. It then flushes data before publishing and flushing the mapping, allocation count and modification ID. After read-back verification it clears and flushes the record. Disk identity remains stable. The checksum detects accidental damage and does not authenticate untrusted images.

After an interruption, keep the disk detached from VirtualBox and other editors. Run inspect first. A valid pending record reports recovery_required and pending_sector with the pre-write allocation figures. Preserve a complete copy before recovery. Free host space first if necessary. To complete the recorded write, run the following commands.

~~~powershell
python tools/vdi.py recover build/blank.vdi
python tools/vdi.py validate build/blank.vdi
~~~

Recovery is explicit and repeatable. A complete record can replay even if the original command never reported success. Normal reads, writes and clones reject an occupied journal. A torn record, mismatched metadata or inconsistent length can require restoration from a known-good backup. Never clear the record manually. A clean disk passes recovery without changes. Host process exit tests do not establish physical power-loss durability.

## Evidence on one Windows host

The working tree and an empty folder produced the same images. The SHA-256 of the developer VDI is `adb4abbe061237a083541ebf516c674e795c5595b175ddc159fe44ea05881fb8`, of the live ISO `3f8139b174c6e071040338be8d3fbf96e2ffe3c6636230733356eea06fdf417f`, of the installer ISO `574f932f4e099bf28327f55baf8f4d47968bf1c858802e6f352e82a48e598906` and of the recovery ISO `f28d8df439f0a5c0a06711b056f94d5b9618d8fc72b1abe7bb12d38219342850`. All suites [listed above](#reproduce-on-windows) passed on these images in VirtualBox 7.2.24 on one Windows 11 computer. See build/manifest.json for input and artifact hashes, build/boot.map for symbols and the following generated transcripts.

- **folders-live.log** and **folders-disk.log** show every folder command on the live ISO and on a disk. **folders-restart.log** reads the files after a cold boot and fills the disk. **folders-damaged.log**, **folders-fallback.log** and **folders-repaired.log** follow single changed bits in a file and in a header. **folders-absent.log** boots a disk without a home partition.
- **desktop-main.log** and the **desktop-*.png** screenshots record the desktop workflow, **desktop-save.log** and **desktop-start.log** the installed desktop before and after a restart.
- **install-sector-*.log** record six pre-flush cuts and completion on the same disk with the regular installer.
- **install-clean.log** records keyboard confirmation. **install-cut-{data,backup,primary,mbr}.log** cover successive power cuts on one target. **install-torn-{payload,backup,primary,mbr}.log** record refusals on damaged clones. **resume-media.log** links the interrupted source and new target IDs and records the unchanged source hash. **resume-install.log**, **resume-write.log** and **resume-restart.log** cover installation and persistence on that clone. **install-cache.log** records completion after three missing writes. **install-lost.log** and **install.log** record detection of a missing EFI sector and retry with the normal ISO on a separate disk. The **published** and **installed** write and restart logs track each guest marker across boots without the DVD. **install-media.log** records the installer and unchanged control VDI hashes.
- **live.log** and **live-control.log** show the two RAM sessions, application runs, shell restart and shutdown. **live-media.log** records the unchanged ISO and disposable control VDI hashes. **live.png** and **live-control.png** show the console warning.
- **write.log** shows EFI exit, memory map processing, initial absence, a random marker, ATA flushes, directory listing, overwrite and removal. The volume accepts 32 files and rejects file 33. A deleted slot is reused. Both text tools process a 240-byte file. After a deliberate shell fault the replacement shell reads the original marker and repeats the worker checks.
- **migrated.log** verifies read, append and word count after converting a synthetic MS5FS001 fixture.
- **restart.log** shows the same marker, updated text and persistent deletion after power-off in a new VM.
- **recover.log** shows rollback to the previous text after a byte flip in the newest snapshot.
- **repaired.log** confirms that a fresh write after recovery survives a cold boot.
- **shutdown.log** records a fresh overwrite and final flush. Before cleanup the harness requires VirtualBox to report power-off. **reboot.log** verifies the overwrite and the original marker in another VM.
- **control.log** shows absence on an independent copy of the pristine image. It also records PS/2 editing, listing and calculation, followed by a clear-screen check.
- **prompt.png** and **console.png** show the prompt and keyboard session. A fresh VM with COM1 disabled repeats the commands. The harness requires byte-identical **local-prompt.png** and **local.png** screenshots. The harness compares two clear-screen captures separated by a wrapped help command. **wrap.png** and **scroll.png** show line wrapping and the end of the file capacity test.
- **bad-app.log** shows two rejected calculator launches after a byte flip in executable code. The scheduler probe then reuses all four slots. A paired launch with the damaged calculator in the second slot fails before the first program can print. Both text programs launch and read a new file.
- **extended.log** shows discovery and repeated launches of echo. **bad-extra.log** shows launch rejection after a code byte changes. **duplicate-extra.log** confirms that an extension named calc cannot replace the original calculator.
- **invalid.log** shows FAIL root-fs before the prompt after corruption of both snapshots.

## Implementation and review notes

The project sources in boot, user and tools were authored here. Python standard library packing and CRC routines run only on the build host. The sparse writer allocates touched MiB blocks and a block map, producing a 7 MiB file for a 128 MiB virtual disk. The GPT contains a 96 MiB FAT32 ESP, a 34-sector text volume and a read-only program partition starting at 85 sectors. Each extra program adds 17 sectors.

Rust provides bounded slices and direct access to the EFI calling convention and device registers. Rust emits separate freestanding kernel, shell and application objects. LLD links each alone with default libraries disabled. The builder rejects PE imports in each binary and unexpected symbol origins in the kernel link map. A negative test wraps the object in a static library and confirms rejection. boot/memory.rs supplies compiler memory routines. Inlined compiler and core operations still need provenance review. This is preliminary evidence. Nix pinning, independent builds, broader dependency checks and human review remain open.

boot/main.rs takes the UEFI memory map into a 128 KiB static buffer and retries stale keys up to three times. It exits boot services, disables maskable interrupts and passes the map and stride to boot/paging.rs. The unsigned image requires x86-64 NX support and four-level paging.

The bootstrap allocator trusts disjoint firmware descriptors. It takes 2,056 conventional frames between 1 MiB and 4 GiB for permanent page tables, one per shell code page plus three for constants, stack and thread-local storage, and one shared zero page. The boot CPU identity maps the low 4 GiB with supervisor-only 4 KiB pages. Code is read-only and executable. The shared zero page is read-only and non-executable. Remaining mapped pages are writable and non-executable. Page zero and the page below the 64 KiB kernel stack are absent. This broad identity map includes reserved regions. It is specific to this VM and provides no isolation between kernel components.

boot/frames.rs tracks the remaining conventional frames with a 128 KiB bitmap. Each bit represents a 4 KiB page below 4 GiB. The allocator searches from the lowest word that may have free bits. It skips low memory below 1 MiB and runtime pages. Each owned frame is cleared on acquisition and release. Only the boot CPU can allocate or release frames, with maskable interrupts disabled.

During startup the kernel admits one fewer frame than a probe worker needs and tries to build its address space. A worker needs seven frames plus one per shell code page. Boot requires that construction fail and restore the original count before admitting the rest of memory. The serial line `MS5 frames=dynamic partial-oom=ok` confirms that check. This exercises partial allocation failure under a temporary limit. It does not qualify memory pressure across a full system.

The handoff loads CR3 and switches RSP to the aligned stack top before calling kernel::start using the Win64 ABI with 32 bytes of shadow space. boot/traps.rs installs the GDT, TSS and IDT with a shared 16 KiB emergency stack. Kernel page faults resume only at the three expected probe sites. Each boot checks a supervisor write to code, a read of the guard page and an instruction fetch from data. Check the serial log for both trap-14 success lines before storage initialization. An unexpected kernel fault stops execution and names its place, as in `FAIL trap-13 general-protection at image+000000000005f3f2`. The number counts from the start of the kernel image, so `build/boot.map` names the function. A page fault adds the address that was asked for. Nested faults and faults during the initial table switch have no reliable recovery. The kernel starts one built-in shell after mounting storage.

### Local console

boot/console.rs records the UEFI Graphics Output Protocol framebuffer before the final memory map. After the kernel takes control it writes 32-bit RGB or BGR pixels directly. The console supports the current firmware mode only. It requires a linear buffer below 4 GiB, 640 to 4096 pixels wide and 400 to 2160 pixels high. Unsupported modes fall back to COM1. The default mode on this host was 1024 by 768. Earlier boot faults still require serial diagnostics.

boot/font.rs defines original 5-column glyphs for printable ASCII, the Latin-1 supplement (U+00A0 through U+00FF), €, and the 69 modern Greek letters and monotonic forms in U+0386 through U+03CE. A separate 10 by 16 pixel renderer builds all 11,172 modern Hangul syllables from consonant and vowel components in the same cell. Non-breaking space is blank. The font combines the 53 Latin-1 base-letter and accent pairs into the same glyphs as their precomposed forms. Unsupported glyphs use a placeholder. Curved quotes, dashes, bullets and arrows show as the nearest sign that the font has. The signs for frames, blocks and shades in U+2500 through U+259F are no glyphs. The console draws them as rectangles from edge to edge of a cell, so the lines of neighbors meet. Each cell stores a glyph ID, the grouping state so editing and scrolling retain the preceding character's context, and the ink and paper that a program chose. boot/sheet.rs keeps up to 160 by 80 cells and a second screen of the same size for programs that draw the whole display. The console remembers what every cell shows and paints the cells that differ after each piece of output, without reading video memory. The header and footer stay fixed. The console has no scrollback or display mode switching.

### Keyboard layouts and display checks

Run `display` to see the active text size, palette, framebuffer dimensions and console grid. The following commands work at the shell prompt. Tab completes their arguments.

- `display large` doubles the text and cursor in the console body. `display normal` restores the original size. Changing size clears the visible grid. Files and command history survive. The header and footer keep their original dimensions.
- `display contrast` redraws visible cells in white on black with a bright crimson cursor and accents, the same colors as high contrast on the desktop. `display color` restores the standard palette. Changing the palette preserves the current text size.
- A row is tinted by how it begins, with the rules of the Terminal window: the folder in front of ` ms5> ` in pale gold and the mark in crimson, rows that begin with `error:`, `FAIL` or `usage:` in light red, rows that begin with `MS5 ` in a dimmer gold. The character that completes or breaks such a beginning repaints its row, so drawing a row cell by cell and repainting it give the same pixels. `tools/smoke.py modes` compares both on every display size.
- Use `display save` to keep both choices in `display.cfg` on a writable guest disk. Disk boots load this file before the shell starts. Use `display load` to undo unsaved changes. The first save needs one free file slot. Repeating the same save leaves the previous snapshot intact.
- The file is ordinary text. Inspect it with `cat display.cfg`. Move it with `mv display.cfg old.cfg` to return to defaults on the next boot. A malformed file triggers a warning and is never overwritten by `display save`. Move it aside before saving again.
- Settings survive `clear`. Live and recovery sessions start at defaults and save only in RAM. Serial-only systems cannot save framebuffer settings.

The firmware resolution stays fixed. The smoke runner requests 800 by 600 and 1280 by 1024 using the VirtualBox setting `VBoxInternal2/EfiGraphicsResolution` before powering on separate VMs. These yield 62 by 24 and 102 by 45 text grids at normal size, or 31 by 12 and 51 by 22 at double size. See compact.log and large.log plus the corresponding layout, scroll and clear screenshots. Each test compares the reported geometry to the requested mode, checks PNG dimensions, scrolls past the last row and compares the two clear-screen captures byte for byte.

Type `layout` to see the current PS/2 map. Select `layout us`, `layout uk`, `layout dvorak`, `layout greek` or `layout korean`. Disk boots use US QWERTY unless a valid `layout.cfg` selects another map. Press **F1** to restore US QWERTY and clear Shift and Caps Lock state if you lose track of the layout. This does not erase text already typed. Layout changes affect subsequent scan codes only. UK Shift+3 types £ and Shift+grave types ¬. AltGr remains unsupported.

Use `layout save` to save the current map, or `layout save korean` to choose a boot preference while continuing to type commands in US mode. The named form accepts any of the five layouts. Run `layout load` to apply the saved choice immediately. F1 changes only the active map. Press F1 and run `layout save` to make US the boot default again.

The first save takes one ordinary file slot. Inspect the record with `cat layout.cfg`. If the file contains other data, move it with `mv layout.cfg oldmap` before saving. A malformed record leaves the current layout alone and triggers a warning. Live and recovery boots start in US mode and keep saves in RAM only.

For Greek text, type the ASCII command and filename first, for example `write keys `. Press **F3** to switch to Greek and clear modifiers. The letter rows follow the physical US keys below.

~~~text
qwertyuiop   ;ςερτυθιοπ
asdfghjkl    ασδφγηξκλ
zxcvbnm      ζχψωβνμ
~~~

Press the physical semicolon key **after** a vowel for tonos. Shift+semicolon adds dialytika. For ΐ, type I without Shift, then Shift+semicolon, then semicolon. Backspace removes the whole group. Press **F1** to resume US commands. File contents retain the original UTF-8 bytes. Searches remain byte-sensitive and filenames remain ASCII. Polytonic Greek is outside this subset.

For Korean two-set input, type `write keys ` in US mode, press **F4**, type `gksrmf` on the physical US keys, then press **F1** and Enter. Run `cat keys` to see 한글. F4 also finishes any active syllable. Shift selects doubled consonants on R, E, Q, T and W and the vowels ㅒ and ㅖ on O and P. Caps Lock has no effect on Korean letters. Try `rkqtk` for 갑사 or `Rhk` for 꽈. Backspace deletes the whole group, including the active syllable.

Alternatively, send UTF-8 over COM1 or use physical hexadecimal input. Type `write keys ` and then press F2, type `D55C`, press Enter, press F2, type `AE00`, press Enter and press Enter once more to save. Run `cat keys` to see 한글. Each modern syllable occupies one cell whether entered as a single scalar or as a leading consonant, vowel and optional trailing consonant. Backspace removes the whole syllable. Files retain the input encoding. Uncombined keys produce conjoining jamo. Compatibility jamo and historical clusters remain unsupported.

Press **F2**, type up to six hexadecimal digits using the physical US keys and press Enter to insert one Unicode scalar. For example, F2 then 20AC then Enter inserts €. Backspace removes a digit during entry and Esc cancels. Non-hex and excess digits are ignored. Enter discards invalid scalars and control codes. Outside entry, Backspace removes one console group. For example, type e, press F2, enter 301 and press Enter. The console shows é. One Backspace removes the letter and the acute accent together.

The console and editor share the same limited grouping rules. Combining marks U+0300 through U+036F and variation selectors U+FE00 through U+FE0F extend the previous group. An ASCII space starts a fresh boundary, keeping leading marks separate from the prompt. Regional indicators form pairs. The console groups skin tones and zero-width joiners for common emoji in U+2600 through U+27BF and U+1F300 through U+1FAFF. These sequences use a single fallback cell. Full Unicode grapheme segmentation, script shaping and wide terminal cells remain open. Other terminals may assign different widths.

Storage and COM1 preserve the original UTF-8 encoding. For example, the precomposed é occupies two bytes and e followed by U+0301 occupies three. Literal searches distinguish the two.

COM1 accepts UTF-8. A malformed sequence or C1 control invalidates the line through Enter. The shell rejects a line exceeding 240 bytes even if the last character would only partially fit.

boot/keyboard.rs decodes translated PS/2 scan codes. It supports Shift, Caps Lock, Backspace, Enter and printable characters. It discards auxiliary mouse bytes. USB keyboards and hotplug remain untested. The smoke test injects a typo followed by Backspace and a corrected character, then lists applications and calculates 6 times 7.

### Input interrupts

On this VirtualBox profile the kernel routes active-high edge-triggered IRQ1 and IRQ4 through the I/O APIC at 0xfec00000 to vectors 65 and 66 on the boot CPU. It enables keyboard interrupts after receiving the PS/2 scanning acknowledgement and enables receive interrupts on COM1 when present. The interrupt handlers save volatile registers and x87/SSE state on IST1, drain a bounded amount of input, acknowledge the local APIC and return to the interrupted context. Only the shell consumes queued input.

Run `irqs` for hexadecimal counts of PS/2 and COM1 interrupt deliveries, software queue overflows and successful SATA commands. A single interrupt can carry several bytes. The queue holds 511 events. On overflow it discards pending input and inserts event 256 before the newest event. The shell rejects the affected line through the next newline. The boot check exercises queue wraparound, ordering and overflow before enabling interrupts.

The shell no longer polls input ports. COM1 transmission and AHCI readiness checks still use polling. The separate power-test image reads its serial acknowledgement directly while interrupts are masked inside a storage command. Routing is specific to this VM. Hardware FIFO overruns during long kernel calls and physical device routing remain unqualified.

### User tasks and prototype ABI 1

tools/build.py compiles the shell at optimization level 2 and links it at 0x100020000. The builder validates section extents, permissions and the entry offset before embedding one to four 4 KiB executable pages followed by a read-only, non-executable constants page. Shell code begins at 0x100021000. The shell and its probe workers use the same image layout. Catalog applications retain the MS5APP02 layout with code at 0x100001000 and constants at 0x100002000.

For all tasks, offsets in the following description are relative to 4 GiB. Offset 0x4000 maps a writable non-executable stack. Offset 0x18000 maps a writable, non-executable page for thread-local storage. All other user pages start absent. The stack has an unmapped guard on each side. Low identity mappings remain supervisor-only. Each task has a separate page-table root and private stack at the same virtual address. At launch only the supervisor mappings are shared. Each task has private code and constants. boot/task.rs enters user mode through IRETQ with interrupts enabled, IOPL zero and Win64 stack alignment.

The native shell calls INT 0x80 with the operation in RCX, buffer address in RDX and length in R8. RAX returns the result or all ones on rejection. Win64 volatile registers may change. The gate checks the saved user code selector and switches to a dedicated 32 KiB IST2 stack. This private interface has no Linux ABI compatibility.

- **0** consumes the next keyboard or serial event. UTF-8 bytes occupy the low one to four bytes, first byte least significant, with zero padding. Event 256 signals overflow, 257 signals invalid text and 258 signals an unsupported serial escape sequence. Event 259 finishes Korean composition. Events 512 plus an ASCII letter code carry Korean two-set keys with Shift applied. These tags cannot be packed UTF-8. When the queue is empty, the CPU sleeps until an interrupt unless a worker is runnable. In that case it returns all ones so user code can retry.
- **1** accepts a byte string and returns its length. Shell output is immediate. Application output is buffered until successful exit.
- **2** submits a printable filesystem command, `help`, `pwd`, `layout`, `display`, `mem`, `ticks` or `irqs` and returns the submitted length. The kernel prints results and errors directly.
- **3** reads the count of delivered local APIC ticks. The ticks command displays it in hexadecimal through call 2. The count is uncalibrated and may miss time during long kernel calls.
- **4** halts the machine. Only the shell may use operations 0, 2 and 4. Disk applications can print with operation 1.
- **5** identifies the shell as zero or returns the worker mode. Mode 5 identifies a disk application.
- **6** starts the built-in worker in mode 1 through 4 supplied in RDX. Only the shell may start it and only when all children are idle.
- **7** returns the result for the zero-based slot in RDX to the shell. Slots 0 through 3 retain results until the next batch. Zero means no result, one means normal completion, 255 means diagnostic failure and 6, 13 or 14 identify CPU faults. A worker calling this operation learns whether the scheduler has preempted it. A child passes 1 in RDX to reset that indicator.
- **8** requests child exit on the next timer tick. RDX zero means success.
- **9** launches the calculator with printable arguments from the shell. Zero indicates successful launch. Call 7 reports completion.
- **10** launches a named application from the built-in or discovered program list. The first space separates the name from its arguments. Unknown names, occupied slots and invalid images return all ones. Only the shell may launch programs.
- **11** lists the catalog for the shell. Listing does not verify disk contents.
- **12** clears the local console and sends terminal clear and home sequences to COM1. Only the shell can request this.
- **13** requests a final disk flush and S5 power-off. Only the shell can request this. The shell waits for all launched children before accepting another command. There is no multi-session shutdown protocol.
- **14** starts all four diagnostic modes as a batch. Only the idle shell can start a batch.
- **15** loads two catalog commands separated by one vertical bar. Both programs must load successfully before either runs. The shell waits for both results.
- **16** reserves one anonymous, non-executable 4 KiB page for the calling child. Reservation consumes no private frame. RDX selects index 0 through 15. Index zero starts at 0x100006000. Each child can hold 64 KiB of additional memory.
- **17** unmaps the indexed child page and invalidates its translation before releasing the frame. Both page operations return the virtual address on success. Duplicate maps, absent pages on unmap, invalid indices and calls by the shell return all ones.
- **18** returns the free frame count to the shell. Run `mem` to display the count in hexadecimal. Multiply by 4096 for available bytes in this allocator.
- **19** reports the calling child's heap slot state for the index in RDX. Zero means absent, one reserved, two shared zero and three private. Invalid indices and shell requests return all ones. No physical addresses are exposed.
- **20** sets the calling task's FS base within its private thread-local storage page. RDX holds an eight-byte aligned offset from 0 through 4088. Success returns the previous offset. Invalid requests return all ones and preserve the current base.
- **21** returns the starting byte offset of the final console group in a printable UTF-8 line. Only the shell may call it. Invalid input returns all ones. Backspace scans at most one 240-byte line and erases one cell.

- **22** returns one shared ASCII completion byte for a printable shell input line, or zero if no extension is possible. Only the shell may call it. The kernel reads the line and returns the byte in RAX. The shell appends it and repeats until completion stops.

- **23** reports live mode to the shell.
- **24 and 25** open and save an existing note. **26 and 27** start and save a new note. Only the shell may use these calls. The entire 256-byte record must fit in its private stack page. The name occupies 16 zero-padded bytes. Open returns the text length. Save takes the text length in R8. The filesystem reports the commit outcome on the console.

- **28** draws a page of local files for the shell. Calls **29** and **30** show the full current or previous contents for that selection. R8 holds the zero-based index. RDX points to the same stack record as call 24. The first 16 bytes receive the selected name. The remainder holds the zero-padded search text between calls. Returns the number of files, zero for an empty volume or all ones on rejection.
- **31** displays a missing name from the previous snapshot, using the index and stack record format of call 28. It returns the count and fills the record with the selected name and text. This call makes no filesystem changes.

Calls 1, 2, 9, 10, 15, 21 and 22 require nonempty buffers wholly inside the constants or stack page. Shell calls 1 and 21 accept up to 240 bytes. The others, including application output, accept up to 112 bytes per call. The task cannot change mappings during a call. Before displaying a prompt the shell checks rejection of unknown calls, supervisor addresses, page crossings, integer wraparound, empty buffers and oversized buffers. The normal serial tests check tick advancement across an edited input line except during shutdown.

The supported VM uses xAPIC at 0xfee00000. Vector 64 increments the tick counter on IST1 and acknowledges the interrupt. The legacy PIC is masked. Only the boot CPU runs. Timer calibration remains open.

### Thread-local storage

The shell and each child receive a cleared 4 KiB page at 0x100018000 with FS pointing to its first byte. For native extensions the loader copies up to 256 initializer bytes into the start of this page before launch. The kernel disables CR4.FSGSBASE and uses IA32_FS_BASE to select the task's offset after switching page tables. User programs must leave the FS selector alone. Address-space permissions enforce isolation. The selected offset is a pointer into the page, with no bounds enforcement on subsequent FS-relative instructions.

Try `pair vmem tls A | vmem tls B`. A stores a value at offset 8 and B at 4088. Each checks the initial zero word, independent values at offset zero and the selected offset, rejection of invalid offsets, a recoverable heap fault and a timer switch. The smoke runner reverses the pair to test slot reuse. The shell writes a marker on startup and checks for a cleared word every time it restarts. Shell recovery clears the page and restores offset zero. Child exit or failure drops the page with the address space.

This native interface supports one thread per task. ELF and PE thread-local initialization and multiple threads sharing an address space remain open.

### Anonymous demand paging

Run `run vmem` to reserve all 16 slots. The program reads the last word of eight pages, checks for zero, then writes distinct values to all 16. It checks each transition with operation 19, verifies the stored words and releases every page.

A first read maps the shared zero page read-only. A first write to a reservation or a write to that shared page obtains a cleared private frame. The CPU retries the faulting instruction after the kernel replaces the translation. Copy-on-write is limited to zero pages. There is no process cloning or file-backed paging.

The user page-fault entry exchanges RDX with the hardware error word and tags the error in bit 63. The scheduler saves the remaining registers and reads CR2. It retries only user data faults with error 4 or 6 on a reservation or error 7 on a shared zero mapping. Allocation failure, instruction fetches, unreserved addresses and unexpected protection faults terminate the child with result 14. Kernel fault handling is unchanged.

`pair vmem stale | vmem` deliberately reads an unmapped word in the first program. Expect one successful report and one program failure. The serial test checks the free frame count, launches the diagnostic again and verifies the shell still works.

### Scheduling and fault recovery

boot/schedule.rs handles timer interrupts from user mode. It saves the 40-byte CPU return frame, 15 general registers and 512 bytes of x87/SSE state. It visits the shell and occupied child slots in round-robin order, switches CR3 and restores the selected context before IRETQ. Kernel calls are serialized. A tick during a kernel input or storage wait acknowledges the timer without switching tasks. Scheduling supports one shell and up to four children. Only the slot count is fixed. Each launch obtains pages from the shared allocator. Extended register state such as AVX remains unsupported.

Run **probe** to start four workers together. Each checks that its stack starts clear and stores a distinct value at the same address used by the shell. It loads the mode number into R12 and XMM15 before waiting for timer preemption. Each worker fills all 16 private page slots, rejects a duplicate and an out-of-range map, then verifies both register values and its own stack and heap words after resuming. It unmaps the last page, rejects a second unmap and reads back zero after remapping. Workers leave their reservations and shared mappings in place to exercise cleanup. The shell checks its own value after each worker. The first worker exits normally. The other workers read a guard page, execute an invalid opcode and attempt privileged halt respectively. The kernel discards their contexts and returns the fault vectors to the shell. A new worker receives a cleared stack and fresh context. The normal serial tests repeat the probe on valid mounts except during shutdown.

Run **probe-restart** to launch a diagnostic batch and immediately trigger an invalid opcode in the shell. For user exceptions 6, 13 and 14 the kernel cancels all outstanding workers, clears the shell stack and starts the shell again without remounting the volume. Unsaved input is lost. A second fault before the shell reaches input stops the guest to avoid a restart loop. Other unhandled exceptions still stop the guest. The fault probes use the diagnostic worker.

### Applications and child lifetime

Run this sequence on a fresh disk. The two spaces after the filename in the append command include one literal leading space in the added text.

~~~text
apps
write note red
append note  dragon
cp note backup
mv backup saved
run wc saved
grep saved dragon
run calc 6 * 7
~~~

Expect two words and ten bytes, the line `red dragon` and the answer 42. The shell accepts direct commands and the explicit `run` form. The word counter splits on ASCII spaces. Search matches a case-sensitive literal substring and prints the entire stored line. Both programs receive a snapshot of the first named file. Missing input produces an absent-file error. Neither program can modify storage.

Try `pair calc 6 * 7 | wc saved` to run two independent programs. The bar separates commands. Each receives its own arguments and file snapshot. The shell accepts the next command after both finish. The kernel buffers up to 512 bytes per application and displays each successful result together on exit. Output order depends on completion. Faults or overflow discard that application's output. The smoke test repeats a successful pair three times, rejects malformed pairs and checks that a missing or damaged second program prevents the first from running.

Try `calc 6 * 7` or `calc -17 / 3` at the serial prompt. Each invocation evaluates two signed 64-bit decimal integers separated by a space-delimited operator. The five operations are addition, subtraction, multiplication, division toward zero and remainder. Syntax errors, arithmetic overflow and division by zero return to the prompt. Desktop, scientific and decimal modes remain open.

The builder packs calc, wc, grep, vmem and ms5p into native MS5APP02 records in GPT partition 3 at sectors 198690 through 198774. The embedded apps.idx catalog stores a 16-byte name, CRC32 and one file-input flag per program. Record order determines the disk offset. Only wc, grep and ms5p receive a file snapshot. The first sector of each record holds an eight-byte format tag, a little-endian entry offset and the padded program name. One page of code and one page of constants follow. boot/disk.rs reads the fixed extent through AHCI on each launch, checks the tag, name and entry range, then compares all 17 sectors against a build-time CRC32. The CRC detects accidental damage. The unsigned image has no authenticity guarantee. The first five slots remain pinned to the build.

### Inspect an MS5P frame

Run the preinstalled `ms5p` program from the persistent guest, live session or an installed guest. Try this synthetic [DATA fixture](protocol/ms5p/data.bin) at the guest prompt.

~~~text
write capture 4d533550010400000000000500112233445566778899aabbccddeeff080200ff01000001518000ff804d35
run ms5p capture
~~~

Expected output

~~~text
MS5P datagram DATA index=255 count=256 bytes=5 hops=8 ttl=86400s
Offline inspection only. Identity and delivery unverified.
~~~

Supply one frame as contiguous upper- or lowercase hexadecimal digits. A leading zero byte selects the length-prefixed serial format. The file must contain exactly one complete record. A file holds up to 240 hex digits, enough for 120 binary bytes, including up to 82 payload bytes in a datagram or 78 with a serial prefix. Use `append capture HEX` for additional digits within the file limit. The command reads a private file snapshot, checks [MS5P framing](MS5P.md#framing-prototype) and displays header fields. It never prints the protected payload. The shell echoes typed input, so use only synthetic data. A RECEIPT type alone proves no delivery. There are no guest network operations.

### Plan an MS5P message

Use `run ms5p NAME plan PAYLOAD_LIMIT` to estimate the size of a new DATA message containing the file's literal text bytes. Choose a payload limit from 1 through 1024 bytes. For example, use an unused filename in a disposable guest.

~~~text
write sample abcdefg
run ms5p sample plan 3
~~~

Expected output

~~~text
DATA plan payload=7 fragments=3 datagram=121 serial=133 bytes
Offline preview only. Nothing sent.
~~~

The fragments carry 3, 3 and 1 bytes. Each datagram adds a 38-byte header and each serial record adds another four bytes. The totals exclude retransmissions and future protection overhead. Plan mode reads up to 240 stored text bytes without hex decoding. It leaves the file unchanged and creates no queue entry.

### Preview an MS5P relay

Use the DATA capture above with `run ms5p NAME relay ELAPSED_MS PAYLOAD_LIMIT`. Enter elapsed custody time as an unsigned decimal number of milliseconds up to 4294967295 and a payload limit from 1 to 1024 bytes.

~~~text
run ms5p capture relay 1001 5
Relay preview hops=7 ttl=86398s datagram=43 serial=47 bytes
Offline preview only. Nothing sent.
~~~

The preview subtracts one hop and rounds 1,001 ms up to two seconds. The five-byte payload fits exactly. The datagram includes a 38-byte header and the serial record adds a four-byte prefix. Try `run ms5p capture relay 0 4` to see the link limit refusal. A frame also needs at least one incoming hop and one full second of remaining lifetime after custody.

Each preview starts from the unchanged file. It checks one frame and cannot authorize forwarding, authenticate a peer or establish a route.

### Adding a native program

After the normal build, create a fresh disk with an unused output filename.

~~~powershell
python tools/extend.py build/ms5linux-echo.vdi echo
~~~

Boot a disposable copy. Run `apps`, `run echo hello world` and `pair echo first | echo second`. The new disk has an empty text volume. The tool checks the existing EFI and built-in binary hashes against build/manifest.json, compiles the requested programs and reuses the EFI unchanged. It never transfers files from a working disk.

Supply one to eight first-party source names. Each names a user/NAME.rs file with a matching Win64 entry point and an optional raw user/NAME.tls initializer. Use an ASCII letter followed by up to 15 letters or digits. Names must be distinct even when folded to lowercase. The compiler uses the same fixed RX and read-only pages as the built-ins. Extensions can print and use private memory. They receive no file snapshots. The echo fixture checks that its initializer contains the four bytes `echo` followed by zeros and clears the word on each invocation.

The kernel scans additional 17-sector records at mount. An MS5APP03 header starts with the same layout as MS5APP02 through byte 27. Bytes 28 through 31 contain the little-endian CRC32 of the record with that field zeroed. Bytes 32 and 33 hold the little-endian initializer length. The bytes starting at 34 hold the initializer followed by zero padding to 512 bytes. An invalid header or duplicate name disables extension discovery. Each launch rechecks the partition bounds, name, entry offset and full checksum before scheduling. A malformed partition extent prevents all program loads. The disk supplies both extension code and CRC. **Use only trusted source and disposable disks.** No signatures, dynamic linking or foreign executable support are provided.

### Child lifetime

boot/process.rs lends each child four page-table frames, its code and constant frames, a stack and a thread-local page. Catalog applications start with eight frames. Workers also own any additional shell code frames. The first stack byte gives the argument length followed by the argument bytes. At offset 128 another length byte precedes up to 240 file bytes. Zero indicates no file. A failed read or validation drops the unpublished address space. On exit or fault, the scheduler switches to another address space before releasing its initial frames and all outstanding private pages. Shell restart cancels the batch. The smoke runner compares free frame counts before and after each normal serial workload, including failed paired launches, worker faults and shell restart. Swapping and multicore allocation remain open.

### Persistent storage

A disk has two writable volumes. MS5FS002 holds the settings files in 34 sectors, described under [SATA completion interrupts](#sata-completion-interrupts). MS5FS003 holds everything under `/home`. boot/vfs.rs joins them into one tree for the shell and the desktop.

### Programs for Linux, macOS and Windows

Type the path of a program, or `run NAME ARGUMENTS`. A command with a slash is always a file. The kernel looks at the first bytes and accepts these files:

| Format | Accepted | Refused with a reason |
| --- | --- | --- |
| ELF64 for x86-64 | Fixed (`ET_EXEC`) from 64 KiB to 1 GiB or above 4 GiB, and position independent. A file that names an interpreter (`PT_INTERP`) gets it from `/home/Linux`, with the shared libraries that it loads | Other processors, parts that overlap or lie outside the file, an interpreter that is not there |
| PE32+ for x86-64 | Console subsystem. Imports are matched with 65 functions of kernel32.dll. Others may be imported but not called | Other subsystems and processors |
| Mach-O for x86-64 | Executables that start with `LC_UNIXTHREAD` | Files that name a loader or a library |

**Linux calls**

The kernel answers 189 call numbers. These do what they do on Linux:

- Files: read, write, readv, writev, pread64, pwrite64, open, openat, creat, close, close_range, stat, fstat, lstat, newfstatat, lseek, truncate, ftruncate, fallocate, access, faccessat, faccessat2, dup, dup2, dup3, fcntl, utime, utimes, futimesat, utimensat, statfs and fstatfs.
- Folders and links: getdents64, getcwd, chdir, fchdir, mkdir, mkdirat, rmdir, unlink, unlinkat, rename, renameat, renameat2, symlink, symlinkat, readlink and readlinkat.
- Terminal and waiting: ioctl for the mode, the size in letters and points, the bytes that wait and the job that has the keyboard, poll, ppoll, select, pselect6, the epoll calls, eventfd, pipe and pipe2.
- Memory: brk, mmap, mremap, mprotect, munmap and madvise. A page that left, or lost a right, is gone for the processor at once.
- Programs and threads: fork, vfork, clone, execve, wait4, exit, exit_group, futex, set_tid_address, set_robust_list, arch_prctl, sched_yield, getpid, gettid and getppid.
- Jobs: setpgid, getpgid, getpgrp, setsid and getsid. wait4 asks for one child, any child or the children of a job, and with its options also hears of children that halted or go on.
- Signals: rt_sigaction, rt_sigprocmask, rt_sigreturn, rt_sigpending, rt_sigsuspend, rt_sigtimedwait, sigaltstack, pause, kill, tkill and tgkill. kill reaches one program, the programs of a job or all of them.
- Time and clocks: clock_gettime, clock_getres, gettimeofday, time, times, nanosleep, clock_nanosleep, alarm, getitimer, setitimer, timer_create, timer_settime, timer_gettime, timer_getoverrun and timer_delete. A program has one alarm clock and up to eight clocks of its own. They tell the whole program, one thread or nobody, once or again and again.
- Identity and limits: uname, sysinfo, getrusage, the user and group numbers, also those for files, getrlimit, prlimit64, sched_getaffinity, getcpu and getrandom.
- Saving: fsync, fdatasync, sync and syncfs write what a program still holds.
- Accepted without an effect: chmod, chown and their relatives, umask, flock, and the calls that set a user, a group or a priority.

link, mknod, chroot and mount are refused as not allowed, sockets as "no network". Everything else returns "function not implemented". If the program then fails, the shell names the first such call.

**`trace`** in the shell lists every call of the Linux programs that run after it, on the serial line only, until it is typed again. A line names the thread, the number of the call, its first three values in hexadecimal, the name of the file if the call has one, and the answer: a value, an error as its negative number, or that the thread waits. `call 104 257 4 555555586442 8000 statm = 5` is thread 104 opening `statm` below the folder that it holds as handle 4. This is how the missing parts of `/proc` were found that htop gave up on.

**`/proc`** is made up when a program reads it (boot/facts.rs):

- `/proc/N` for every program, and `/proc/N/task/T` for each of its threads, with `stat`, `statm`, `status`, `cmdline`, `comm`, `maps` and `mounts`. `self` leads to the program that asks. `exe` is a link to the file that the program runs.
- `stat` has all 52 fields of Linux. The true ones are the numbers of the program and of the one that started it, whether a thread works or sleeps, its processor time in hundredths of a second, the count of threads, the start time and the memory. The kernel adds the cycles of the processor to a thread whenever the thread gives the processor away, and counts them from the same moment as its ticks.
- `cmdline` is read from the memory of the program, where its arguments stand, so it shows what the program itself would see.
- For the system: `stat` with the busy and idle time of the processor and the second of the start, `uptime`, `loadavg` with the threads that work and all threads, `meminfo`, `cpuinfo`, `version`, `mounts` and `filesystems`. Load averages are not kept and read as zero.

**Jobs and pausing.** Every program belongs to a job, which Linux calls a process group, and to a session. Signals from the keyboard go to a job, and one job at a time has the keyboard.

- The programs that the shell starts for one command are one job with the number of the first of them. That job has the keyboard. A copy of a program stays in the job of its maker, and `execve` changes nothing.
- A Linux shell makes jobs of its own: `setpgid` puts it or one of its children into a job, and the ioctl `TIOCSPGRP` gives a job the keyboard. `TIOCGPGRP` and `TIOCGSID` read the job and the session back. `setsid` begins a session unless the program leads a job, which is refused as on Linux.
- Signals 19 to 22 (SIGSTOP, SIGTSTP, SIGTTIN and SIGTTOU) halt a program that has no handler for them. Number 19 can be neither caught nor blocked nor ignored. Signal 18 (SIGCONT) lets a halted program go on, also when the program blocks or ignores it, and so does signal 9, which then ends it. A halted program takes no other signal until then. A halt and a go-on that both still wait undo each other.
- A halted program is never chosen by the scheduler. All its threads rest where they are, and a call that waited goes on waiting afterwards. It keeps its memory and its files.
- `wait4` reports a halted child with option 2 (`WUNTRACED`) as status `0x7f` with the number of the signal above it, and a child that goes on with option 8 (`WCONTINUED`) as `0xffff`, each of them once. The parent gets signal 17 when a child halts, unless its handler was set with `SA_NOCLDSTOP`.
- Ctrl+C, Ctrl+\ and Ctrl+Z become signals 2, 9 and 20 for the job that has the keyboard. Ctrl+Z is the key at the place `VSUSP` of the terminal's mode. A program can change the key, turn it off, or read keys one by one and halt itself, as Vim does.
- A program that reads the keyboard while another job has it gets signal 21 and halts until the keyboard is its own. If it ignores or blocks that signal, the read fails with "input/output error". A program that changes the mode of the terminal from such a job gets signal 22 and halts in the same way, and may go ahead if it ignores or blocks the signal. A full-screen program that was sent behind the prompt therefore rests before it draws, and shells, which hold these signals back, work as on Linux.
- `/proc/N/stat` and `status` show the state `T` for a halted program, and `stat` has the job and the session in its fifth and sixth field.

The shell of the system builds its own `jobs`, `fg` and `bg` on this (boot/schedule.rs). When every program that it started for the command in front has halted, it keeps the command under a number from 1 to 8, with the job that had the keyboard and the mode that the terminal was in, and shows its prompt. `fg` gives both back and sends signal 18 to the programs that the shell started and to those that share a job with them. Jobs that a Linux shell among them halted itself stay halted, because that shell decides about them. `bg` sends the signal only, and the keyboard stays with the shell. A kept command is named after the first 64 bytes that were typed for it. Its programs keep their numbers and their places in the table of tasks while other commands come and go, and they count as programs of Task Manager and of `/proc` all the time. What happened to them is said before the next prompt. While the shell waits at its prompt, it saves what programs behind it wrote as soon as that is a second old.

A command cannot be kept while the shell waits for its text, which is the case for `PROGRAM > FILE` and for a program in front of a filter of the shell. Ctrl+Z then sends nothing and says why.

**The terminal** of a program is the text console or the Terminal window. [The design](design.md#terminal) describes it. `TERM` is `xterm`. What a program writes passes a parser for the sequences that xterm and the Linux console share:

- Letters, return, line feed, backspace, tab and bell. Line feeds also return to the first column while the program leaves that mode on.
- The cursor: up, down, left, right, to a row, a column or both, to the next or previous line, forward and back by tabs, remember and restore.
- Erasing: the screen or a line from the cursor, up to the cursor or whole, and a number of cells. Empty cells take the paper of the pen.
- Inserting and deleting lines and cells, scrolling up and down, a part of the screen that scrolls alone, index and reverse index, and the mode in which letters push the rest of their row.
- The pen: sixteen colors for ink and paper, the 256 colors and colors by their parts as the nearest of those, bold, faint, underlined and swapped. Slanted, blinking, hidden and crossed out letters look as usual.
- Modes: the second screen (47, 1047, 1049), the cursor shown or hidden (25), wrapping at the last column (7), and the second form of the cursor keys (1). Others are accepted and do nothing, among them the mouse and marks around pasted text.
- The set of drawing signs that programs choose with `ESC ( 0`, and repeating the last letter.
- Questions: where the cursor is, whether the terminal works, and what kind it is. The answers arrive as typed keys. Text that the system prints itself gets none.
- Titles and other texts for the terminal are swallowed, and so is every sequence that is not in this list.

Keys that are no letters arrive as a terminal sends them: `ESC [ A` to `D` for the cursor keys, `ESC [ H` and `F` for Home and End, `ESC [ 2 ~`, `3 ~`, `5 ~` and `6 ~` for Insert, Delete, Page Up and Page Down. After a program asked for the other form, the first six start with `ESC O`.

**Rows that scrolled away.** The sheet keeps the last 1024 rows that left the first screen at its top: by a line feed in the last row, by a program that scrolls a part which begins at the top, or because the terminal got fewer rows. A program that has the second screen adds none. The view can be moved back over these rows: with Shift and Page Up or Page Down in the text console, and with the wheel, the bar and the same keys in the Terminal window, which asks the kernel with the call `VIEW`. New rows do not move a view that is back, a typed key returns it to the screen, and `clear`, `ESC [ 3 J` and a reset drop the rows. In the Terminal window the wheel presses the arrow keys three times for a program that has the second screen.

**Differences from Linux:** A Linux program sees `/home/Linux` as `/` and your files as `/home`. `/proc` and `/dev` are made up and small. There are no owners and no modes, and a link is a small file that names its target. Mappings that are writable and executable at the same time are refused. What a program writes is collected for up to a second and saved as one change, or at once when it asks. Time that is not the time of day advances in steps of 16 ms, and so do clocks and alarms. `getrandom` needs the RDRAND instruction and fails without it. The alarm clock of a program does not survive `execve`. A parent gets no signal when a halted child goes on, and asks with `wait4` instead. Text for the terminal never halts a program, whichever job it is in (the mode `TOSTOP` does nothing), and a program in any job may give the keyboard away. Jobs whose shell has ended get no signal for that. There is no network.

A program may use all memory except 16 MB that the system keeps, 2048 separate areas and 64 open handles. All programs together have 192 open files, 16 pipes and 32 threads. A stack is 8 MB.

`python tools/programs_smoke.py` runs the samples on the live ISO and on a disk, including crashes, Ctrl+C and a comparison of free memory, pipelines of the three samples with the filters of the shell and with each other, output into files, a script that names its interpreter, and `samples/check.rs` with its 164 checks, which also start child processes and threads, send signals, set clocks and alarms, fill pipes, ask the terminal where its cursor is, read about themselves in `/proc`, and halt children and whole jobs, let them go on, give the keyboard away and hear of all that with `wait4` and signal 17. The suite pauses a program of each system with Ctrl+Z, runs other commands meanwhile, lists the paused ones with `jobs`, brings them back with `fg` by number, lets one run on with `bg` until the shell reports that it is done, sees a program behind the prompt halt when it wants the keyboard, and requires the same amount of free memory afterwards. The suite then shows the color card of each sample and compares the display with it point by point: sixteen papers, the inks in plain and bold, a frame whose lines must meet, underlined and swapped letters, three shades and text that the cursor placed. It fills the text console three times over, presses Shift with Page Up and Page Down and compares the rows of the display before and after, point for point. One of them covers 250 MiB of low memory with pages of the program, filled with ones, and sleeps. The kernel keeps its notes about a program in that region and must still read its own. Files placed in `build/third-party` join the test disk.

### Home volume (MS5FS003)

boot/volume.rs implements the volume over a small block device interface. boot/ahci.rs provides the partition, boot/live.rs page frames, and tools/check_volume.rs a simulated disk for the host checks. The numbers are little-endian.

- **Blocks** hold 4 KiB. Every pointer is a block number and the CRC-32 of that block's contents, so each read is checked against its parent. Block number zero in a pointer stands for a block of zeros.
- **Superblocks** at blocks 0 and 256 hold `MS5FS003`, a 64-bit generation, the size in blocks, a 16-byte identity, the root folder and a CRC-32. The newest valid one counts.
- **Items** take 48 bytes plus their name and an optional note, which holds the old place of items in the trash. The 48 bytes are the kind, tree height, length, time, root pointer and, for folders, the total bytes, items and blocks inside. A folder's contents are blocks of such items after the header `DIR3`. Large files and folders use trees with 512 pointers per block.
- **Changes** never overwrite a block that the last two generations use. The kernel writes new data, new folders up to the root and then flushes. Only after that does it write the other superblock and flush again. A power cut before the second flush leaves the old state, since nothing in it changed.
- **Free space** is not stored. Mounting walks all folders once and builds a map of used blocks. It also compares the totals of every folder. If that walk fails, the volume returns to the older superblock.
- **Errors.** A damaged block affects only what lies below it. If both superblocks lead to damaged folders, the volume mounts read-only and shows what is still readable. After a failed write or flush it refuses further changes until the next start.

The kernel never formats a partition. The build writes the first generation with tools/home.py, a second implementation of the format in Python. The kernel moves neighboring blocks together, up to 128 KiB in one disk command. Writes and reads ahead have separate buffers in boot/buffer.rs, so copying a large file uses both. The kernel also keeps the 48 blocks of folders and trees that it used last. The clock comes from the CMOS and is local time.

### SATA completion interrupts

The tested VirtualBox ICH8 controller reports PCI INTA on IRQ10. The driver requires this routing and uses level-triggered I/O APIC vector 67. The local APIC timer starts before disk mount. While waiting for a command the boot CPU enables interrupts and sleeps. A timer or input interrupt can wake the CPU, but only port-zero completion status can complete the command. The interrupt handler acknowledges the port, then the controller, then the local APIC. The waiting driver checks for errors, slot release and task-file status before using the DMA buffer.

A command error or a missing completion after 1,875 delivered timer ticks, about 30 seconds, disables port interrupts and prevents reuse of the DMA buffer until reboot. A sleeping host drive needs several seconds to wake up. The timeout is uncalibrated and depends on timer delivery. The diagnostic image below waits for only 256 ticks. The driver still polls controller startup and readiness. It serializes operations and does not schedule other tasks during kernel waits.

The `sata` field in `irqs` counts successfully completed commands, including reads during boot. The smoke test requires exactly 36 more completions for one text mutation, covering 17 writes, two flushes and 17 verification reads.

boot/ahci.rs uses an aligned 4 KiB DMA page for settings files, two 128 KiB buffers for the home volume, all below 4 GiB, and one outstanding command. It checks the partition identity and bounds before accessing sectors 198656 through 198689, and the type, start and end of the home partition before its first access. Nothing else is writable through the driver.

boot/fs.rs selects the highest valid generation from two independent 17-sector snapshots. The header contains MS5FS002, a little-endian generation counter, 496 reserved zero bytes and a CRC32 over the first 508 header bytes and 16 data sectors. Those sectors contain 32 fixed records of 16 ASCII name bytes and 240 UTF-8 text bytes excluding C0, DEL and C1 controls, padded with zeros. Lookup scans at most 32 records. Names allow letters, digits, dots, underscores and hyphens except standalone dot and double dot. Empty files are unsupported.

Each mutation writes all 16 data sectors of the inactive copy, flushes and compares every sector with the intended bytes before writing the header. After flushing the header, the driver reads it back and compares all 512 bytes. Only then does the shell report `flushed`. A write, flush or verification failure halts the monitor. The other slot remains untouched. A header verification failure leaves the result uncertain until remount. A successful read may come from a device cache and cannot prove physical durability. One corrupt snapshot permits rollback with possible loss of the last change. Conflicting valid snapshots at the same generation or two invalid copies stop the mount. Tests flip bytes in the last data sector.

Older ASCII-only kernels can reject a snapshot containing non-ASCII text and roll back to an earlier generation or fail to mount. Keep a backup before upgrading and avoid downgrading a modified volume.

A command line holds 240 bytes, as much as a settings file, so `write NAME TEXT` leaves a little less for the text. `new NAME`, `edit NAME` or repeated `append NAME TEXT` commands reach the full 240 bytes. Append requires an existing file and adds no implicit space. The commands `cp FROM TO` and `mv FROM TO` refuse existing destinations. Move reuses the original slot.

### Interrupted writes

Run python tools/power_test.py after the regular build. It builds a diagnostic VDI under build/power with a previous marker and a second file. Only this kernel waits for serial acknowledgement before and after each flush. Each trial overwrites the marker on a fresh disk copy. For each power cut the harness stops the VM at the selected pause and remounts that disk in a new VM. See the cut and check serial logs in the build directory.

The diagnostic suite runs 16 trials, each with a new disposable clone and a second boot to inspect it. Five of them interrupt the home volume while `mv -f` replaces a file in another folder. The moved file must be at its old place with the old target intact or at its new place, never at both or neither, and `check` must pass. The other trials use the settings files. Four interrupt ordinary writes and four interrupt confirmed rollbacks at the same boundaries. For a rollback, the first write must finish and publish generation 1. Recovery must find either that generation with the random marker or generation 2 with the restored original marker, according to the cut point. Generation 0 is never an acceptable rollback result.

Two mismatch trials change the final byte of the last data sector or the header in the inactive slot after its flush. The diagnostic image flushes that change and resumes the ordinary comparison. Expect `FAIL snapshot-data-readback` or `FAIL snapshot-header-readback`, then generation 0 and the intact control file on cold boot.

The additional timeout trial disables port interrupts immediately before the first flush. The harness requires both `FAIL ahci-irq-timeout` and `FAIL write-or-flush` before powering off. A fresh VM must read the previous marker and the unchanged second file. See cut-irq-timeout.log and check-irq-timeout.log. This tests a lost notification. A disk may still complete the flush.

- Before and after the data flush the previous marker must survive.
- After the header write but before its flush either complete marker is valid.
- After the header flush only the new marker is valid.
- The second file must remain unchanged in every case.

This host returned the previous marker at both data pauses and the new marker at both header pauses. VirtualBox may persist pending writes during forced power-off. These tests do not simulate a host power failure, a torn sector or interruption within a device command.

For the home volume, tools/test_volume.py covers those cases on the host. It records every write of random sequences of changes, then mounts the disk as it would look after a power cut at each point, with later writes lost, reordered or torn at sector boundaries. Every one of about 4,100 interruptions must give the state before or after the change that was running. The same program checks full volumes, refused writes, memory shortages and flipped bits, where a read may fail but must never return wrong data.

### Migration from MS5FS001

Use the old powered-off standalone developer disk as input and an unused path for output. Build the current pristine template first, keeping the old disk separate. Run this from the project root.

~~~powershell
python tools/migrate.py previous.vdi upgraded.vdi
~~~

The converter reads the newest valid v1 snapshot, validates names, text and checksums, then creates a fresh v2 disk with two identical generation-zero copies and new disk identifiers. The converter uses the same staged publication and read-back verification as the disk editor. Only text files transfer. It refuses ambiguous generations, a modified template or an existing destination. Boot a copy of the result and verify your files before retiring the original. Differencing disks, raw devices and the older single-marker format are unsupported.

Next gates include verified boot, reclaimable page allocation, general process loading, broader exception handling, and permissions, quotas and encryption for files. No physical hardware, installer, desktop, MS5P, foreign application runtime or native VM host has been qualified.
