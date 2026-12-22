"""Boot the live ISO without storage, then with a marked disposable control disk."""
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import uuid4

from smoke import OUT, boot, inspect_ms5p, vbox, wait_poweroff
import machine
import vdi


def exercise(conn, log, phase, token, vm):
    conn.settimeout(30)

    def receive(end, expected):
        data = bytearray()
        while not data.endswith(end):
            chunk = conn.recv(4096)
            if not chunk or len(data) > 65536:
                raise RuntimeError("incomplete live response")
            log.write(chunk)
            log.flush()
            data.extend(chunk)
        if expected not in data or b"FAIL " in data:
            raise RuntimeError(repr(data[-800:]))

    prompt = b"ms5> "
    receive(prompt, b"MS5 LIVE root=ram")
    conn.sendall(b"vm ca\t\r")
    receive(prompt, b"vm caps\r\nOffline profile only. Native VM execution unavailable.\r\n"
            b"CPU features visible to ms5linux\r\nVMX not exposed\r\nSVM not exposed\r\n"
            b"No virtualization extensions visible. Check firmware or nested VM settings.\r\n"
            b"Firmware enablement unchecked. Offline VM plans available.")
    conn.sendall(b"vm caps Lab\r")
    receive(prompt, b"usage: vm caps")
    conn.sendall(b"df\r")
    receive(prompt, b"MS5FS002 ram generation=0 slots used=0 free=32")
    conn.sendall(b"previous\r")
    receive(prompt, b"error: no previous snapshot")
    inspect_ms5p(conn, receive, live=True)
    for line, expected in [
        (b"pwd", b"/ (live RAM only)"),
        (b"previous", b"\r\ncapture\r\n"),
        (b"layout save dvorak", b"saved in RAM only"),
        (b"layout load", b"layout: dvorak"),
        (b"layout us", b"layout: us"),
        (b"rm layout.cfg", b"saved in RAM only"),
        (b"display save", b"saved in RAM only"),
        (b"display contrast", b"text: normal, contrast"),
        (b"display load", b"text: normal, color"),
        (b"rm display.cfg", b"saved in RAM only"),
        (b"write a z|a", b"saved in RAM only"),
        (b"write b \xc3\xa9", b"saved in RAM only"),
        (b"cat b a b | sort", b"\r\nz|a\r\n\xc3\xa9\r\n\xc3\xa9\r\nms5> "),
        (b"cat b a b | sort -u | tail -n 1", b"\r\n\xc3\xa9\r\nms5> "),
        (b"previous a | head -n 99", b"\r\nz|a\r\nms5> "),
        (b"ls | sort | paste -s", b"\r\na b\r\nms5> "),
        (b"ls | sort | xargs du", b"\r\n3 a\r\n2 b\r\nms5> "),
        (b"write names " + b" ".join([b"b"]*32), b"saved in RAM only"),
        (b"cat names | xargs cat | wc -c", b"\r\n96\r\nms5> "),
        (b"cat names | xargs cat | uniq -c", b"\r\n32 \xc3\xa9\r\nms5> "),
        (b"cat b a b | uniq | wc -l", b"\r\n3\r\nms5> "),
        (b"cat b b a | uniq -d", b"\r\n\xc3\xa9\r\nms5> "),
        (b"cat b b a | uniq -u", b"\r\nz|a\r\nms5> "),
        (b"cat a | grep absent | uniq -c | wc -l", b"\r\n0\r\nms5> "),
        (b"write x -02.50 first", b"saved in RAM only"),
        (b"write y -2.5 tie", b"saved in RAM only"),
        (b"write z -.04", b"saved in RAM only"),
        (b"write big 1000000000000000000000000", b"saved in RAM only"),
        (b"write small +20", b"saved in RAM only"),
        (b"cat big a small z x y | sort -n", b"\r\n-02.50 first\r\n-2.5 tie\r\n-.04\r\nz|a\r\n+20\r\n1000000000000000000000000\r\nms5> "),
        (b"cat x z y | sort -urn", b"\r\n-.04\r\n-02.50 first\r\nms5> "),
        (b"cat small | sort -nn > a", b"usage: ls | sort"),
        *((b"rm " + name, b"saved in RAM only") for name in (b"x", b"y", b"z", b"small", b"big")),
        (b"append names  a", b"saved in RAM only"),
        (b"cat names | xargs cat > b", b"b\r\nerror: too many files\r\nms5> "),
        (b"cat a | xargs cat > b", b"b\r\nerror: invalid name\r\nms5> "),
        (b"cat b", b"\r\n\xc3\xa9\r\nms5> "),
        (b"rm names", b"saved in RAM only"),
        (b"cat b a | sort | paste -s -d , >> joined", b"saved in RAM only"),
        (b"cat joined >> joined", b"saved in RAM only"),
        (b"cat joined", b"\r\nz|a,\xc3\xa9z|a,\xc3\xa9\r\n"),
        (b"previous joined", b"\r\nz|a,\xc3\xa9\r\n"),
        (b"write joined a > b", b"saved in RAM only"),
        (b"cat joined", b"\r\na > b\r\n"),
        (b"rm joined", b"saved in RAM only"),
        (b"cat " + b" ".join([b"a"]*33), b"error: too many files"),
        (b"rm b", b"saved in RAM only"),
        (b"rm a", b"saved in RAM only"),
        (b"write draft original", b"saved in RAM only"),
        ("write draft a,\U0001f30d,,z".encode(), b"saved in RAM only"),
        (b"cat draft | awk -F, '{print NF,$2,$3,$NF}'", b"\r\n4 \xf0\x9f\x8c\x8d  z\r\nms5> "),
        (b"cat draft | awk -F, '{print $3}' >> draft", b"error: empty output"),
        (b"cat draft | awk -F, '{print $2,$2}' | wc -m", b"\r\n4\r\nms5> "),
        ("cat draft | grep \U0001f30d | wc -c".encode(), b"\r\n10\r\n"),
        (b"cat draft | wc -m", b"\r\n7\r\n"),
        (b"cat draft | cut -f 2 -d , | wc -m", b"\r\n2\r\n"),
        (b"cat draft | cut -f 3 -d , | wc -l", b"\r\n1\r\n"),
        (b"cat draft | cut -f 3 -d , >> draft", b"error: empty output"),
        (b"cut draft -c 3", b"\r\n\xf0\x9f\x8c\x8d\r\n"),
        (b"cut draft -f 2-4 -d ,", b"\r\n\xf0\x9f\x8c\x8d,,z\r\n"),
        (b"cut draft -f 3 -d ,", b"\r\n\r\nms5> "),
        (b"cat draft", b"\r\na,\xf0\x9f\x8c\x8d,,z\r\n"),
        (b"previous draft", b"\r\noriginal\r\n"),
        (b"cat draft | cut -c 3 > globe", b"saved in RAM only"),
        (b"cat globe", b"\r\n\xf0\x9f\x8c\x8d\r\n"),
        ("cat globe | sed s/\U0001f30d/terre/ > globe".encode(), b"saved in RAM only"),
        (b"previous globe", b"\r\n\xf0\x9f\x8c\x8d\r\n"),
        (b"cat globe | sed s/r/rr/g", b"\r\nterrrre\r\n"),
        (b"cat globe | sed s/terre// >> globe", b"error: empty output"),
        (b"cat globe", b"\r\nterre\r\n"),
        (b"rm globe", b"saved in RAM only"),
        ("write draft ae\u0301b".encode() + b"\x1b[D\x08", b"saved in RAM only"),
        (b"cat draft", b"\r\nab\r\n"),
        ("write draft a\U0001f469\u200d\U0001f4bbb".encode() + b"\x1b[D\x1b[D\x1b[3~", b"saved in RAM only"),
        (b"cat draft", b"\r\nab\r\n"),
        (b"write draft ac\x1b[D" + "é".encode(), b"saved in RAM only"),
        (b"cat draft", b"\r\na\xc3\xa9c\r\n"),
        (b"write draft text", b"saved in RAM only"),
        (b"rm draft", b"saved in RAM only"),
        (b"restore draft draft", b"saved in RAM only"),
        (b"cat draft", b"\r\ntext\r\n"),
        (b"write draft text", b"saved in RAM only"),
        (b"changes", b"no file changes"),
        (b"preview draft /text/new/", b"\r\nnew\r\n"),
        (b"find text", b"\r\ndraft\r\n"),
        (b"replace draft /text/new/", b"saved in RAM only"),
        (b"revert draft", b"Current: new\r\nPrevious: text"),
        (b"revert draft confirm", b"saved in RAM only"),
        (b"cat draft", b"\r\ntext\r\n"),
        (b"previous draft", b"\r\nnew\r\n"),
        (b"write draft aaaaa", b"saved in RAM only"),
        (b"replace draft /aa/aaa/", b"saved in RAM only"),
        (b"cat draft", b"\r\naaaaaaa\r\n"),
        (b"rm draft", b"saved in RAM only"),
        (b"cat session", b"error: absent"),
        (b"write session " + token, b"saved in RAM only"),
        (b"du", b"\r\n32 session\r\n32 bytes total\r\n"),
        (b"stat session", b"session bytes=32 appendable=208 previous-bytes=absent"),
        (b"cat session", b"\r\n" + token + b"\r\n"),
        (b"wc session", b"1 words, 32 bytes"),
        (b"grep session " + token, b"\r\n" + token + b"\r\n"),
        (b"calc 6 * 7", b"\r\n42\r\n"),
        (b"\x10\x088", b"\r\n48\r\n"),
        (b"\x10\x10", b"calc 6 * 7\r\n42\r\n"),
        (b"irqs", b"sata=00000000"),
    ]:
        conn.sendall(line+b"\r")
        receive(prompt, expected)
    vbox("controlvm", vm, "screenshotpng", OUT/(phase+".png"))
    for line, expected in [
        (b"vm a\t", b"vm audit\r\nOffline profile only. Native VM execution unavailable.\r\n"
         b"VM audit valid=0 invalid=0 name-conflict groups=0"),
        (b"vm audit Lab", b"usage: vm audit"),
        (b"vm update session 2 1024 dynamic 4", b"error: invalid VM profile"),
        (b"vm create Lab 1 512 live 1", b"error: invalid VM settings"),
        (b"vm create Lab 1 512 dynamic 0", b"error: invalid VM settings"),
        (b"vm create Lab 1 512 fixed 0", b"error: invalid VM settings"),
        (b"vm create Lab 1 512 dynamic 4", b"saved in RAM only"),
        (b"vm open session", b"error: invalid VM profile"),
        (b"vm open missing", b"error: absent"),
        (b"vm op\t L\t", b"vm open Lab\r\nOffline profile only. Native VM execution unavailable.\r\n"
         b"Stopped VM handle 1 (8 KiB backed)"),
        (b"vm close 0", b"usage: vm close ID"),
        (b"vm close 4294967296", b"usage: vm close ID"),
        (b"write Label ordinary", b"saved in RAM only"),
        (b"vm lo\t 1 4088 Labe\t", b"Loaded bytes=8"),
        (b"vm load 1 4088 session", b"error: VM range not fully backed"),
        (b"vm verify 1 4088 Label", b"Verified bytes=8"),
        (b"vm sec\t 1", b"RAM disk sectors=8192 nonzero=0/8 volatile"),
        (b"vm sector 1 write 8192 0", b"error: sector outside VM disk"),
        (b"vm sector 1 write 1 4088", b"error: VM range not fully backed"),
        (b"vm sector 1 read 0 18446744073709551615", b"error: VM range not fully backed"),
        (b"vm sector 1 write 0 0 extra", b"usage: vm sector"),
        (b"vm sector 1 read 01 0", b"usage: vm sector"),
        (b"vm sector 1", b"nonzero=0/8"),
        *((f"vm sector 1 write {i} 3584".encode(), b"Transferred 512 bytes") for i in range(8)),
        (b"vm sector 1 write 8191 3584", b"error: RAM disk full"),
        (b"vm sector 1 write 1 3584", b"Transferred 512 bytes"),
        (b"vm sector 1 write 1 1024", b"Transferred 512 bytes"),
        (b"vm sector 1", b"nonzero=7/8"),
        (b"vm sector 1 write 8191 3584", b"Transferred 512 bytes"),
        (b"vm sector 1 read 8191 1024", b"Transferred 512 bytes"),
        (b"vm verify 1 1528 Label", b"Verified bytes=8"),
        (b"vm sector 1 read 1 1024", b"Transferred 512 bytes"),
        (b"vm verify 1 1528 Label", b"error: VM bytes differ"),
        (b"vm load 1 0 missing", b"error: absent"),
        (b"vm load 1 00 session", b"usage: vm load"),
        (b"vm verify 1 0 session extra", b"usage: vm load"),
        (b"vm load 1 18446744073709551615 session", b"error: VM range not fully backed"),
        (b"vm load 1 18446744073709551616 session", b"usage: vm load"),
        (b"vm sh\t L\t", b"vm show Lab\r\n"),
        (b"write Label BAF803B04FEEB04BEEF4", b"saved in RAM only"),
        (b"vm he\t 1 0 Labe\t", b"Loaded bytes=10"),
        (b"vm serial 1 0 10", b"error: protect VM code pages read-only first"),
        (b"write Label 00zz", b"saved in RAM only"),
        (b"vm hex 1 0 Label", b"error: expected pairs of hexadecimal digits"),
        (b"write Label ebfe", b"saved in RAM only"),
        (b"vm hex 1 20 Label", b"Loaded bytes=2"),
        (b"write Label BAf903B041eef4", b"saved in RAM only"),
        (b"vm hex 1 30 Label", b"Loaded bytes=7"),
        (b"write Label baf803eceeeceeeceef4", b"saved in RAM only"),
        (b"vm hex 1 40 Label", b"Loaded bytes=10"),
        (b"write Label bafd03eca80174fbbaf803eceef4", b"saved in RAM only"),
        (b"vm hex 1 60 Label", b"Loaded bytes=14"),
        (b"vm protect 1 0 1 ro", b"VM page permissions updated"),
        (b"vm ex\t", b"No recorded serial exits"),
        (b"vm exits 0", b"usage: vm exits [ID]"),
        (b"vm exits 1 2", b"usage: vm exits [ID]"),
        (b"vm ser\t 1 0 10 3", b"Software serial paused, instructions remaining=253"),
        (b"vm handles", b"serial-paused remaining=253"),
        (b"vm sector 1 read 1 0", b"error: resume or stop"),
        (b"vm media detach 1", b"error: resume or stop"),
        (b"vm exits 1", b"No recorded serial exits"),
        (b"vm resume 1 0", b"usage: vm serial"),
        (b"vm resume 1 257", b"usage: vm serial"),
        (b"vm serial 1 0 10", b"error: resume or stop"),
        (b"vm load 1 0 Label", b"error: resume or stop"),
        (b"vm map 1 1 1", b"error: resume or stop"),
        (b"vm copy 1", b"error: resume or stop"),
        (b"vm protect 1 0 1 rw", b"error: resume or stop"),
        (b"vm res\t 1 2", b"Software serial paused, instructions remaining=251"),
        (b"vm resume 1", b"Software x86 HLT, virtual COM1: OK\r\n"),
        (b"vm resume 1", b"error: no paused diagnostic"),
        (b"vm serial 1 0 10 3", b"Software serial paused"),
        (b"vm stop 1", b"Software serial diagnostic stopped"),
        (b"vm stop 1", b"error: no paused diagnostic"),
        (b"vm exits 1", b"handle 1 exit=stop offset=5 completed=3\r\n"
         b"handle 1 exit=halt offset=9 completed=6\r\nms5> "),
        (b"vm input 1 idle", b"error: no paused diagnostic"),
        (b"vm serial 1 40 10", b"Waiting for virtual COM1 input, instructions remaining=255"),
        (b"vm resume 1", b"Waiting for virtual COM1 input, instructions remaining=255"),
        (b"vm handles", b"serial-waiting remaining=255 queued=0"),
        (b"vm in\t 1 A", b"Virtual COM1 queued=1"),
        (b"vm input 1 " + b"x"*64, b"error: virtual COM1 input full"),
        (b"vm handles", b"serial-paused remaining=255 queued=1"),
        (b"vm resume 1", b"Waiting for virtual COM1 input, instructions remaining=253"),
        (b"vm input 1  B", b"Virtual COM1 queued=2"),
        (b"vm resume 1", b"Software x86 HLT, virtual COM1: A B\r\n"),
        (b"vm serial 1 40 10 1", b"Software serial paused"),
        (b"vm input 1 " + b"x"*64, b"Virtual COM1 queued=64"),
        (b"vm stop 1", b"Software serial diagnostic stopped"),
        (b"vm serial 1 40 10", b"Waiting for virtual COM1 input, instructions remaining=255"),
        (b"vm stop 1", b"Software serial diagnostic stopped"),
        (b"vm serial 1 0 9", b"error: instruction outside VM code range"),
        (b"vm serial 1 20 2 255", b"Software serial paused, instructions remaining=1\r\n"),
        (b"vm resume 1 1", b"error: VM instruction limit"),
        (b"vm resume 1", b"error: no paused diagnostic"),
        (b"vm serial 1 30 7", b"error: unsupported virtual port"),
        (b"vm serial 1 4095 2", b"error: VM range not fully backed"),
        (b"vm serial 1 0 121", b"usage: vm serial"),
        (b"vm serial 1 0 0", b"usage: vm serial"),
        (b"vm exits", b"handle 1 exit=port offset=5 completed=2\r\n"
         b"handle 1 exit=limit offset=0 completed=256\r\n"
         b"handle 1 exit=fetch offset=9 completed=5\r\n"),
        (b"vm serial 1 60 14 4", b"Software serial paused, instructions remaining=252"),
        (b"vm input 1 Q", b"Virtual COM1 queued=1"),
        (b"vm resume 1", b"Software x86 HLT, virtual COM1: Q"),
        (b"vm exits 1", b"handle 1 exit=halt offset=13 completed=11"),
        (b"vm serial 1 60 14", b"error: VM instruction limit"),
        (b"vm protect 1 0 1 rw", b"VM page permissions updated"),
        (b"rm Label", b"saved in RAM only"),
        (b"vm create lab 1 512 live 0", b"saved in RAM only"),
        (b"vm create LAB 1 512 fixed 1", b"saved in RAM only"),
        (b"write LaB MS5VM001 0 512 fixed 1", b"saved in RAM only"),
        (b"vm create Pair 1 512 install 65536", b"saved in RAM only"),
        (b"vm create pair 1 512 live 0", b"saved in RAM only"),
        (b"vm audit", b"Invalid VM plan: LaB\r\nHost name conflict: Lab lab LAB\r\n"
         b"Host name conflict: Pair pair\r\nVM audit valid=5 invalid=1 name-conflict groups=2"),
        (b"vm plan PAIR 1 512 live 0", b"Host name conflict: Pair\r\nHost name conflict: pair\r\n"
         b"Projected valid plans=6"),
        (b"previous", b"\r\nPair\r\n"),
        *((b"rm "+name, b"saved in RAM only") for name in (b"lab", b"LAB", b"LaB", b"Pair", b"pair")),
        (b"write slot0 MS5VM001 1 512 fixed 262145", b"saved in RAM only"),
        (b"vm budget 1 512 4 slot0", b"error: invalid VM profile"),
        (b"vm budget 1 512 4 session", b"error: invalid VM profile"),
        (b"vm budget 4294967295 0 0", b"Valid plans=1\r\nvCPU required=1 remaining=4294967294\r\n"
         b"RAM MiB required=512 shortfall=512\r\nInitial VDI MiB required=2 shortfall=2"),
        (b"vm space", b"VDI estimate (MiB) virtual=4 initial=2 maximum=6"),
        *((f"vm create slot{i} 1 512 fixed 262144".encode(), b"saved in RAM only") for i in range(1, 30)),
        (b"vm plan Extra 1 512 fixed 2", b"Preview only. File table full."),
        (b"vm plan Lab 2 1024 fixed 8", b"Projected valid plans=30 vCPU=31\r\n"
         b"Memory MiB guest=15872 video=3840 host=1024\r\nTotal RAM MiB=20736\r\n"
         b"VDI estimate (MiB) virtual=7602184 initial=7602244 maximum=7602244\r\n"
         b"Preview only. Use vm update to save."),
        (b"vm show Lab", b"1 512 dynamic 4 boot=disk"),
        (b"vm create Extra 1 512 fixed 2", b"error: full"),
        (b"df", b"slots used=32 free=0"),
        (b"vm update Lab 2 1024 fixed 8", b"saved in RAM only"),
        (b"vm handles", b"handle 1 Lab vCPU=1 RAM-MiB=512 backed-KiB=8 stopped\r\nVM handles=1"),
        (b"vm open Lab", b"Stopped VM handle 2"),
        (b"vm open slot1", b"Stopped VM handle 3"),
        (b"vm open slot2", b"Stopped VM handle 4"),
        (b"vm open Lab", b"error: close a VM handle first"),
        (b"vm copy 1", b"error: close a VM handle first"),
        (b"vm diff 1 2", b"error: VM memory sizes differ"),
        (b"vm diff 3 3", b"error: choose two different VM handles"),
        (b"vm diff 0 3", b"usage: vm diff LEFT_ID RIGHT_ID"),
        (b"vm diff 3 4 extra", b"usage: vm diff LEFT_ID RIGHT_ID"),
        (b"vm map 3 2 1", b"VM page range updated"),
        (b"vm map 3 1 1", b"VM page range updated"),
        (b"vm map 4 1 2", b"VM page range updated"),
        (b"vm d\t 3 4", b"Different VM pages=0"),
        (b"vm unmap 3 2 1", b"VM page range updated"),
        (b"vm unmap 4 1 1", b"VM page range updated"),
        (b"vm diff 3 4", b"Page 1 left-only\r\nPage 2 right-only\r\nDifferent VM pages=2"),
        (b"vm diff 4 3", b"Page 2 left-only\r\nPage 1 right-only\r\nDifferent VM pages=2"),
        (b"vm ma\t 1 1 3", b"VM page range updated"),
        (b"vm load 1 8180 session", b"Loaded bytes=32"),
        (b"vm ver\t 1 8180 ses\t", b"Verified bytes=32"),
        (b"vm protect 1 2 2 ro", b"VM page permissions updated"),
        (b"vm protect 1 2 3 rw", b"error: range contains unbacked pages"),
        (b"vm unmap 1 1 2", b"error: VM page is read-only"),
        (b"vm load 1 8180 Lab", b"error: VM page is read-only"),
        (b"vm verify 1 8180 session", b"Verified bytes=32"),
        (b"vm protect 1 0 1 ro", b"VM page permissions updated"),
        (b"vm load 1 0 Lab", b"error: VM page is read-only"),
        (b"vm pages 1", b"Read-only pages: 0 2 3\r\n"),
        (b"vm protect 1 0 4 rw", b"VM page permissions updated"),
        (b"vm load 1 8180 session", b"Loaded bytes=32"),
        (b"vm protect 1 4294967295 2 ro", b"error: range contains unbacked pages"),
        (b"vm protect 1 1 0 ro", b"usage: vm protect"),
        (b"vm protect 1 1 1 rx", b"usage: vm protect"),
        (b"vm protect 1 1 1 ro extra", b"usage: vm protect"),
        (b"vm load 1 536870880 session", b"Loaded bytes=32"),
        (b"vm load 1 536870881 session", b"error: VM range not fully backed"),
        (b"vm protect 1 131071 1 ro", b"VM page permissions updated"),
        (b"vm load 1 536870880 session", b"error: VM page is read-only"),
        (b"vm verify 1 536870880 session", b"Verified bytes=32"),
        (b"vm map 1 3 2", b"error: range overlaps backed pages"),
        (b"vm unmap 1 3 2", b"error: range contains unbacked pages"),
        (b"vm pages 1", b"Guest pages (4 KiB) fixed=0,131071 extra: 1 2 3\r\n"),
        (b"vm map 1 131070 2", b"error: select interior guest pages"),
        (b"vm map 1 4294967295 2", b"error: select interior guest pages"),
        (b"vm map 1 0 1", b"usage: vm pages"),
        (b"vm unmap 1 1 0", b"usage: vm pages"),
        (b"vm pages 1 2", b"usage: vm pages"),
        (b"vm map 1 4 14", b"error: limit 16 extra pages per handle"),
        (b"vm unmap 1 2 2", b"VM page range updated"),
        (b"vm verify 1 8180 session", b"error: VM range not fully backed"),
        (b"vm map 1 2 1", b"VM page range updated"),
        (b"vm verify 1 8180 session", b"error: VM bytes differ"),
        (b"vm unmap 1 2 1", b"VM page range updated"),
        (b"vm map 1 131056 15", b"VM page range updated"),
        (b"vm handles", b"handle 1 Lab vCPU=1 RAM-MiB=512 backed-KiB=72 stopped"),
        (b"vm map 2 1 3", b"VM page range updated"),
        (b"vm pages 2", b"Guest pages (4 KiB) fixed=0,262143 extra: 1 2 3\r\n"),
        (b"vm verify 2 536870880 session", b"error: VM range not fully backed"),
        (b"vm verify 2 8180 session", b"error: VM bytes differ"),
        (b"vm protect 2 0 4 ro", b"VM page permissions updated"),
        (b"vm close 2", b"VM handle closed"),
        (b"vm load 2 0 session", b"error: unknown VM handle"),
        (b"vm diff 3 2", b"error: unknown VM handle"),
        (b"vm open Lab", b"Stopped VM handle 5"),
        (b"vm pages 5", b"Guest pages (4 KiB) fixed=0,262143 extra:\r\n"),
        (b"vm load 5 0 session", b"Loaded bytes=32"),
        (b"vm protect 2 0 1 rw", b"error: unknown VM handle"),
        (b"vm map 2 1 1", b"error: unknown VM handle"),
        (b"vm close 2", b"error: unknown VM handle"),
        (b"vm handles", b"VM handles=4"),
        (b"repair", b"error: repair requires a persistent disk"),
        (b"rollback", b"modified Lab"),
        (b"rollback confirm", b"saved in RAM only"),
        (b"cat Lab", b"\r\nMS5VM001 1 512 dynamic 4\r\n"),
        (b"rollback", b"modified Lab"),
        (b"rollback confirm", b"saved in RAM only"),
        (b"run vmem", b"16 released"),
        (b"vm protect 1 0 1 ro", b"VM page permissions updated"),
        (b"vm serial 1 40 10", b"Waiting for virtual COM1 input"),
        (b"vm diff 3 1", b"error: resume or stop"),
        (b"vm media detach 5", b"Detached RAM disk 1"),
        (b"probe-restart", b"MS5 shell restart fault=6"),
        (b"\x10cat Lab", b"\r\nMS5VM001 2 1024 fixed 8\r\n"),
        (b"vm handles", b"VM handles=0"),
        (b"vm media", b"Detached RAM disks=0/4 volatile"),
        (b"vm exits 1", b"handle 1 exit=shell-reset offset=3 completed=1\r\n"
         b"handle 1 exit=limit offset=6 completed=256\r\n"
         b"handle 1 exit=halt offset=13 completed=11\r\n"
         b"handle 1 exit=port offset=5 completed=2\r\n"
         b"handle 1 exit=limit offset=0 completed=256\r\n"
         b"handle 1 exit=fetch offset=9 completed=5\r\n"
         b"handle 1 exit=stop offset=3 completed=1\r\n"
         b"handle 1 exit=stop offset=0 completed=1\r\nms5> "),
        (b"vm exits 5", b"No recorded serial exits"),
        (b"vm close 5", b"error: unknown VM handle"),
        (b"vm open Lab", b"Stopped VM handle 6"),
        (b"vm handles", b"handle 6 Lab vCPU=2 RAM-MiB=1024 backed-KiB=8 stopped"),
        (b"vm close 6", b"VM handle closed"),
        (b"vm space", b"Valid saved plans=30 (host free space unknown)\r\n"
         b"VDI estimate (MiB) virtual=7602184 initial=7602244 maximum=7602244"),
        (b"vm audit", b"Invalid VM plan: slot0\r\nVM audit valid=30 invalid=1 name-conflict groups=0"),
        (b"vm fit 31 20735 7602244", b"Memory MiB guest=15872 video=3840 host=1024\r\n"
         b"Budget comparison only. Valid plans=30\r\nvCPU required=31 remaining=0\r\n"
         b"Total RAM MiB required=20736 shortfall=1"),
        (b"vm f\t 3 2816 262156 Lab slot29", b"Total RAM MiB required=2816 remaining=0"),
        (b"vm fit 3 0 0 Lab Lab", b"error: duplicate VM plan"),
        (b"vm fit 3 4294967296 0", b"usage: vm fit"),
        (b"vm budget 30 15872 7602243", b"Valid plans=30\r\nvCPU required=31 shortfall=1\r\n"
         b"RAM MiB required=15872 remaining=0\r\nInitial VDI MiB required=7602244 shortfall=1\r\n"
         b"Maximum VDI MiB required=7602244 shortfall=1"),
        (b"vm budget 3 1536 262156 Lab slot29", b"Valid plans=2\r\nvCPU required=3 remaining=0\r\n"
         b"RAM MiB required=1536 remaining=0\r\nInitial VDI MiB required=262156 remaining=0\r\n"
         b"Maximum VDI MiB required=262156 remaining=0"),
        (b"vm budget 3 1536 262156 Lab slot0", b"error: invalid VM profile"),
        (b"vm update slot1 1 1048576 fixed 262144", b"saved in RAM only"),
        (b"vm open slot1", b"Stopped VM handle 7"),
        (b"vm load 7 1099511627744 session", b"Loaded bytes=32"),
        (b"vm verify 7 1099511627744 session", b"Verified bytes=32"),
        (b"vm verify 7 1099511627776 session", b"error: VM range not fully backed"),
        (b"vm sector 1", b"error: unknown VM handle"),
        (b"vm sector 7 write 536870911 1099511627264", b"Transferred 512 bytes"),
        (b"vm copy 0", b"usage: vm copy ID"),
        (b"vm copy 7 extra", b"usage: vm copy ID"),
        (b"vm map 7 1 16", b"VM page range updated"),
        (b"vm load 7 4090 session", b"Loaded bytes=32"),
        (b"vm protect 7 1 16 ro", b"VM page permissions updated"),
        (b"vm co\t 7", b"Copied stopped VM handle 8"),
        (b"vm handles", b"handle 8 slot1 vCPU=1 RAM-MiB=1048576 backed-KiB=72 stopped"),
        (b"vm verify 8 4090 session", b"Verified bytes=32"),
        (b"vm diff 7 8", b"Different VM pages=0"),
        (b"vm load 8 1099511627744 Lab", b"Loaded bytes="),
        (b"vm diff 7 8", b"Page 268435455 contents\r\nDifferent VM pages=1"),
        (b"vm load 8 1099511627744 session", b"Loaded bytes=32"),
        (b"vm load 8 4090 Lab", b"error: VM page is read-only"),
        (b"vm protect 8 1 1 rw", b"VM page permissions updated"),
        (b"vm diff 7 8", b"Page 1 permissions\r\nDifferent VM pages=1"),
        (b"vm load 8 4090 Lab", b"Loaded bytes="),
        (b"vm diff 7 8", b"Page 0 contents\r\nPage 1 contents permissions\r\nDifferent VM pages=2"),
        (b"vm verify 8 4090 session", b"error: VM bytes differ"),
        (b"vm verify 7 4090 session", b"Verified bytes=32"),
        (b"vm unmap 7 1 1", b"error: VM page is read-only"),
        (b"vm sector 7 write 536870911 0", b"Transferred 512 bytes"),
        (b"vm sector 7", b"nonzero=0/8"),
        (b"vm close 7", b"VM handle closed"),
        (b"vm sector 8", b"RAM disk sectors=536870912 nonzero=1/8 volatile"),
        (b"vm sector 8 read 536870911 0", b"Transferred 512 bytes"),
        (b"vm verify 8 480 session", b"Verified bytes=32"),
        (b"vm copy 7", b"error: unknown VM handle"),
        (b"vm verify 8 1099511627744 session", b"Verified bytes=32"),
        (b"vm media detach 08", b"usage: vm media"),
        (b"vm media detach 8", b"Detached RAM disk 2"),
        (b"vm sector 8", b"error: no RAM disk attached"),
        (b"vm media detach 8", b"error: no RAM disk attached"),
        (b"vm me\t", b"disk 2 sectors=536870912 nonzero=1/8\r\nDetached RAM disks=1/4 volatile"),
        (b"vm copy 8", b"Copied stopped VM handle 9"),
        (b"vm sector 9", b"error: no RAM disk attached"),
        (b"vm close 8", b"VM handle closed"),
        (b"vm open Lab", b"Stopped VM handle 10"),
        (b"vm media attach 10 2", b"error: detach current RAM disk first"),
        (b"vm media detach 10", b"Detached RAM disk 3"),
        (b"vm media attach 10 2", b"error: RAM disk capacity mismatch"),
        (b"vm media attach 9 1", b"error: unknown detached disk"),
        (b"vm media attach 9 2", b"\r\nRAM disk attached\r\n"),
        (b"vm media attach 10 2", b"error: unknown detached disk"),
        (b"vm media discard 2 confirm", b"error: unknown detached disk"),
        (b"vm sector 9 read 536870911 512", b"Transferred 512 bytes"),
        (b"vm verify 9 992 session", b"Verified bytes=32"),
        (b"vm media discard 3", b"usage: vm media"),
        (b"vm media discard 3 confirm extra", b"usage: vm media"),
        (b"vm media attach 10 3", b"\r\nRAM disk attached\r\n"),
        *((cmd, expected) for i in range(4) for cmd, expected in (
            (b"vm open Lab", f"Stopped VM handle {11+i}".encode()),
            (f"vm media detach {11+i}".encode(), f"Detached RAM disk {4+i}".encode()),
            (f"vm close {11+i}".encode(), b"VM handle closed"))),
        (b"vm media detach 9", b"error: detached disk table full"),
        (b"vm sector 9", b"nonzero=1/8"),
        (b"vm media discard 4 confirm", b"Detached RAM disk discarded"),
        (b"vm media detach 9", b"Detached RAM disk 8"),
        (b"vm media", b"Detached RAM disks=4/4 volatile"),
        (b"vm media discard 8 confirm", b"Detached RAM disk discarded"),
        (b"vm media attach 9 8", b"error: unknown detached disk"),
        (b"vm close 9", b"VM handle closed"),
        (b"vm close 10", b"VM handle closed"),
        (b"cat session", b"\r\n" + token + b"\r\n"),
    ]:
        conn.sendall(line+b"\r")
        receive(prompt, expected)
    conn.sendall(b"shutdown\r")
    receive(b"MS5 shutdown discarding RAM files\r\n", b"MS5 shutdown discarding RAM files")
    wait_poweroff(vm)


def run():
    optical = OUT/"ms5linux-x86_64.iso"
    before = sha256(optical.read_bytes()).digest()
    with TemporaryDirectory(dir=OUT) as directory:
        disk = Path(directory)/"control.vdi"
        vdi.create(disk, 65536)
        args = machine.parser().parse_args(["--root", directory, "create", "Live",
                                            "--disk", str(disk), "--iso", str(optical)])
        profile = machine.run(args)
        if profile["boot_order"] != ["iso", "disk"] or not profile["iso"]["read_only"]:
            raise ValueError("unexpected live boot settings")
        optical = Path(profile["iso"]["path"])
        vdi.write_sector(disk, 2048, uuid4().bytes * 32)
        original = sha256(disk.read_bytes()).digest()
        try:
            for phase, target in (("live", None), ("live-control", disk)):
                boot(target, phase, uuid4().hex.encode(), exercise, optical=optical)
        finally:
            vbox("closemedium", "dvd", optical, check=False)
            vbox("closemedium", "disk", disk, check=False)
        if sha256(disk.read_bytes()).digest() != original or sha256(optical.read_bytes()).digest() != before:
            raise RuntimeError("live boot changed media")
        (OUT/"live-media.log").write_text(
            f"Unchanged ISO SHA256 {before.hex()}\nUnchanged control VDI SHA256 {original.hex()}\n",
            encoding="ascii")
        print("PASS unchanged ISO and control disk")


if __name__ == "__main__":
    run()
