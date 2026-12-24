"""Use the desktop as a person would, on the build host with overflow checks on.

Every `labels` call also compares the display with a full repaint, so a missed
repaint fails whichever test touches it."""
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from decimal import ROUND_HALF_EVEN, Context, Decimal
from pathlib import Path
import random
import re
from tempfile import TemporaryDirectory
import unittest

from build import ROOT
from desktop_host import Desk, build_host

BREAK = "\u2028"
NOTE = ("readme.txt", "Hello from the console")
PLAN = ("lab", "MS5VM001 4 8192 dynamic 65536")


def setUpModule():
    build_host()


def config(**values):
    return "desktop.cfg", "MS5DESKTOP1 " + " ".join(f"{k}={v}" for k, v in values.items())


class Notes(unittest.TestCase):
    def test_write_save_reopen_and_edit(self):
        with Desk() as d:
            d.key("super+n")
            d.type("Milk\nEggs & \"tea\"")
            self.assertIn("Notepad  -  untitled *", d.texts())
            d.key("ctrl+s")
            d.type("list\n")  # typing replaces the name and keeps the suffix
            self.assertEqual(d.home()["Documents/list.txt"], "Milk\nEggs & \"tea\"")
            texts = d.texts()
            self.assertIn("Notepad  -  list.txt", texts)
            self.assertTrue(any(t.endswith("UTF-8   Saved") for t in texts))
            d.key("alt+f4", "super+e")
            d.item("Documents", 2)
            d.item("list.txt", 2)
            self.assertIn("Notepad  -  list.txt", d.texts())
            d.key("ctrl+end")
            d.type("!")
            d.key("ctrl+s")
            self.assertEqual(d.home()["Documents/list.txt"], "Milk\nEggs & \"tea\"!")

    def test_undo_redo_and_clipboard(self):
        with Desk() as d:
            d.key("super+n")
            d.type("one two")
            d.key("ctrl+a", "ctrl+c", "end", "ctrl+v", "ctrl+v")
            d.key("ctrl+s")
            d.type("a\n")
            read = lambda: d.home()["Documents/a.txt"]
            self.assertEqual(read(), "one two"*3)
            d.key("ctrl+z", "ctrl+z", "ctrl+s")
            self.assertEqual(read(), "one two")
            d.key("ctrl+y", "ctrl+s")
            self.assertEqual(read(), "one two"*2)
            d.key("ctrl+a", "ctrl+x", "ctrl+v", "home", "shift+right", "shift+right", "delete", "ctrl+s")
            self.assertEqual(read(), ("one two"*2)[2:])
            for _ in range(12):
                d.key("ctrl+z")
            self.assertIn("Notepad  -  a.txt *", d.texts())
            for _ in range(12):
                d.key("ctrl+y")
            # Back at the saved text, the title shows no changes.
            self.assertIn("Notepad  -  a.txt", d.texts())

    def test_edits_match_a_plain_text_model(self):
        rng = random.Random(5)
        with Desk() as d:
            d.key("super+n")
            text, at, past = "", 0, []
            for step in range(260):
                kind = rng.random()
                if kind < .5:
                    piece = "".join(rng.choice("abc \n.") for _ in range(rng.randrange(1, 5)))
                    d.type(piece)
                    past.append((text, at))
                    text, at = text[:at]+piece+text[at:], at+len(piece)
                elif kind < .7 and at:
                    d.key("backspace")
                    text, at = text[:at-1]+text[at:], at-1
                elif kind < .8 and at < len(text):
                    d.key("delete")
                    text = text[:at]+text[at+1:]
                elif kind < .9:
                    d.key("left")
                    at = max(0, at-1)
                else:
                    d.key("right")
                    at = min(len(text), at+1)
            d.key("ctrl+s")
            d.type("model\n")
            self.assertEqual(d.home()["Documents/model.txt"], text)
            for _ in range(400):
                d.key("ctrl+z")
            self.assertTrue(any(t.startswith("0 bytes") for t in d.texts()))
            for _ in range(400):
                d.key("ctrl+y")
            self.assertIn("Notepad  -  model.txt", d.texts())

    def test_unsaved_work_is_never_dropped_silently(self):
        with Desk() as d:
            d.tree("write", "/home/Documents/readme.txt", NOTE[1])
            d.key("super+n")
            d.type("draft")
            d.key("alt+f4")
            self.assertIn("Save changes to this note?", d.texts())
            d.key("esc")
            self.assertIn("Notepad  -  untitled *", d.texts())
            # Opening another file asks as well, then continues after saving.
            d.ask("open /home/Documents/readme.txt")
            self.assertIn("Save changes to this note?", d.texts())
            d.click("Save")
            d.type("kept\n")
            self.assertEqual(d.home()["Documents/kept.txt"], "draft")
            self.assertIn("Notepad  -  readme.txt", d.texts())
            d.type("x")
            d.key("alt+f4")
            d.click("Discard")
            self.assertEqual(d.log[-1], "log close Notepad")
            self.assertEqual(d.home()["Documents/readme.txt"], NOTE[1])

    def test_save_dialog_folders_and_names(self):
        with Desk(files=[NOTE]) as d:
            d.tree("folder", "/home/Documents/Work")
            d.tree("write", "/home/Documents/Work/old.txt", "older")
            d.key("super+n")
            d.type("text")
            d.key("ctrl+s")
            for name in (" lead", "a/b", "..", "nowhere/x"):  # nothing can be saved there
                d.key("ctrl+a")
                d.type(name + "\n")
                self.assertIn("Save as", d.texts())
            d.key("ctrl+a")
            d.type("Work\n")  # a folder opens instead
            self.assertIn("In /home/Documents/Work", d.texts())
            d.key("ctrl+a")
            d.type("old.txt\n")
            self.assertIn("Replace old.txt?", d.texts())
            d.key("esc")
            self.assertEqual(d.home()["Documents/Work/old.txt"], "older")
            d.click("Save")
            d.click("Replace")
            self.assertEqual(d.home()["Documents/Work/old.txt"], "text")
            # Settings files keep their own limits, and keep line breaks.
            d.key("ctrl+shift+s", "ctrl+a")
            d.type("/readme.txt\n")
            d.click("Replace")
            self.assertEqual(d.files()["readme.txt"], "text")
            d.type("\nmore")
            d.key("ctrl+s")
            self.assertIn(BREAK, d.files()["readme.txt"])
            d.type("y"*240)
            d.key("ctrl+s")
            self.assertIn("The contents are too large for that place.", " ".join(d.texts()))

    def test_open_dialog_browses(self):
        with Desk() as d:
            d.tree("folder", "/home/Documents/Work")
            d.tree("write", "/home/Documents/Work/deep.txt", "found it")
            d.key("super+n", "ctrl+o")
            self.assertIn("In /home/Documents", d.texts())
            d.double("Work")
            d.double("deep.txt")
            self.assertIn("found it", d.texts())
            d.key("ctrl+o")
            d.type("~/Documents/Getting started.txt\n")
            self.assertIn("Notepad  -  Getting started.txt", d.texts())
            d.key("ctrl+o")
            d.type("missing.txt\n")
            self.assertIn("The item no longer exists.", d.texts())
            d.key("esc")

    def test_find_and_replace(self):
        with Desk() as d:
            d.tree("write", "/home/a.txt", "Red fox, red hen.\nA redder tale of red\n")
            d.ask("open /home/a.txt")
            d.key("ctrl+f")
            d.type("red")
            self.assertIn("1 of 4", d.texts())
            d.key("enter", "enter")
            self.assertIn("3 of 4", d.texts())
            d.key("shift+enter")
            self.assertIn("2 of 4", d.texts())
            d.click("Aa")
            self.assertIn("1 of 3", d.texts())  # the first word has a capital
            d.click("Aa")
            d.key("ctrl+h")
            d.click("Replace with")
            d.type("blue")
            d.click("Replace all")
            d.key("esc", "ctrl+s")
            self.assertEqual(d.home()["a.txt"], "blue fox, blue hen.\nA blueder tale of blue\n")
            d.key("ctrl+z", "ctrl+s")
            self.assertEqual(d.home()["a.txt"], "Red fox, red hen.\nA redder tale of red\n")
            d.key("ctrl+f")
            d.key("ctrl+a")
            d.type("nothing")
            self.assertIn("No match", d.texts())

    def test_replace_row_leaves_the_match_visible(self):
        with TemporaryDirectory() as folder, Desk() as d:
            image = Path(folder)/"screen.ppm"

            def marked(top):
                """Pixels in the color of a selection, below a line of the display."""
                d.shot(image)
                rows = image.read_bytes().split(b"255\n", 1)[1][top*d.size[0]*3:]
                return sum(rows[at:at+3] == b"\x45\x1a\x25" for at in range(0, len(rows), 3))
            for line in range(10, 22):
                d.tree("write", f"/home/{line}.txt", "\n".join(["-"]*line + ["needle"] + ["-"]*40))
                d.ask(f"open /home/{line}.txt")
                d.key("ctrl+f")
                d.type("needle")
                d.key("ctrl+h")
                row = d.find("Replace with")
                self.assertGreater(marked(row.y + row.h), 300, f"line {line} is hidden")
                d.key("esc")

    def test_untouched_bytes_survive(self):
        with Desk() as d:
            crlf, mark = "one\r\ntwo\r\n", "\ufeffmarked\n"
            d.ask("tree bytes\t/home/crlf.txt\t" + " ".join(str(b) for b in crlf.encode()))
            d.ask("tree bytes\t/home/mark.txt\t" + " ".join(str(b) for b in mark.encode()))
            d.ask("tree bytes\t/home/mixed.txt\t" + " ".join(str(b) for b in b"a\r\nb\n\tc"))
            d.ask("tree bytes\t/home/data.bin\t0 1 2 255 254")
            for name, before in (("crlf", crlf), ("mark", mark), ("mixed", "a\r\nb\n\tc")):
                d.ask(f"open /home/{name}.txt")
                d.key("ctrl+end")
                d.type("z")
                d.key("ctrl+s")
                self.assertEqual(d.home()[f"{name}.txt"], before + "z", name)
            d.ask("open /home/data.bin")
            self.assertIn("This is not a text file, so Notepad left it alone.", " ".join(d.texts()))

    def test_changes_by_other_programs(self):
        with Desk() as d:
            d.tree("write", "/home/a.txt", "first")
            d.ask("open /home/a.txt")
            d.tree("write", "/home/a.txt", "second")
            d.wait(30)
            self.assertIn("second", d.texts())  # nothing was edited here
            d.key("end")
            d.type("+mine")
            d.tree("write", "/home/a.txt", "third")
            d.wait(30)
            d.key("ctrl+s")
            self.assertIn("a.txt changed on disk", d.texts())
            d.key("esc")
            self.assertEqual(d.home()["a.txt"], "third")
            d.key("ctrl+s")
            d.click("Replace")
            self.assertEqual(d.home()["a.txt"], "second+mine")
            d.type("!")
            d.tree("remove", "/home/a.txt")
            d.key("ctrl+s")
            self.assertIn("a.txt was moved or deleted", d.texts())
            d.click("Save")
            self.assertEqual(d.home()["a.txt"], "second+mine!")

    def test_draft_survives_a_crash(self):
        with Desk() as d:
            d.tree("write", "/home/a.txt", "saved\r\n")
            d.ask("open /home/a.txt")
            d.key("ctrl+home")
            d.type("typed ")
            d.wait(1)
            d.wait(400)
            self.assertTrue(d.home()[".drafts/notepad"].endswith("typed saved\n"))
            d.ask("restart")
            self.assertIn("Recover unsaved text?", d.texts())
            d.click("Recover")
            self.assertIn("Notepad  -  a.txt *", d.texts())
            d.key("ctrl+s")
            self.assertEqual(d.home()["a.txt"], "typed saved\r\n")
            self.assertNotIn(".drafts/notepad", d.home())
            d.ask("restart")
            self.assertNotIn("Recover unsaved text?", d.texts())

    def test_new_note_buttons_start_an_empty_note(self):
        with Desk() as d:
            d.tree("write", "/home/a.txt", "old text")
            buttons = [lambda: d.click("New note"),  # on the Welcome window
                       lambda: (d.click((1200, 720), buttons=2), d.click("New note")),
                       lambda: (d.key("super"), d.click("New note"))]
            for press in buttons:
                d.ask("open /home/a.txt")
                d.key("alt+f4")
                d.ask("open /home/a.txt")
                d.key("super+left")  # leave the Welcome window visible
                self.assertIn("Notepad  -  a.txt", d.texts())
                press()
                self.assertIn("Notepad  -  untitled", d.texts())
            d.type("precious")
            buttons[1]()
            self.assertIn("Save changes to this note?", d.texts())
            d.key("esc")
            self.assertIn("precious", d.texts())
            # A draft from an interrupted session has to be decided first.
            d.wait(400)
            d.ask("restart")
            self.assertIn("Recover unsaved text?", d.texts())
            buttons[1]()
            d.ask("open /home/a.txt")
            self.assertIn("Recover unsaved text?", d.texts())
            d.click("Recover")
            self.assertIn("precious", d.texts())
            self.assertEqual(d.home()["a.txt"], "old text")

    def test_large_file(self):
        with Desk() as d:
            d.ask("tree fill\t/home/big.txt\t3000000")
            d.ask("open /home/big.txt")
            self.assertTrue(any(t.startswith("3,000,000 bytes") for t in d.texts()))
            d.key("ctrl+end")
            d.type("tail")
            d.key("ctrl+home")
            d.type("head")
            d.key("ctrl+s")
            text = d.home()["big.txt"]
            self.assertEqual((len(text), text[:5], text[-5:]), (3_000_008, "headx", "xtail"))
            d.ask("tree fill\t/home/huge.txt\t5000000")
            d.ask("open /home/huge.txt")
            self.assertIn("Notepad opens files of up to 4 MB.", " ".join(d.texts()))

    def test_pointer_only(self):
        with Desk() as d:
            d.key("super+n")
            d.type("one two")
            page = d.find("one two")
            text = (page.x - page.w//2 + 20, page.y - page.h//2 + 8)

            def menu(action):
                d.click(text, buttons=2)
                d.click(action)
            menu("Select all")
            menu("Copy")
            menu("Cut")
            menu("Paste")
            menu("Paste")
            self.assertIn("one twoone two", d.texts())
            menu("Undo")
            menu("Undo")
            self.assertIn("0 bytes", " ".join(d.texts()))
            menu("Redo")
            self.assertIn("one two", d.texts())
            d.click("Save as")
            d.type("pointer")
            d.click("Save")
            self.assertEqual(d.home()["Documents/pointer.txt"], "one two")
            d.click("New")
            self.assertIn("Notepad  -  untitled", d.texts())
            d.click("Open")
            d.row("pointer.txt")
            d.click("Open")
            self.assertIn("Notepad  -  pointer.txt", d.texts())

    def test_word_selection_and_drag(self):
        with Desk() as d:
            d.key("super+n")
            d.type("alpha beta gamma")
            page = d.find("Line 1, column 17")
            left = page.x - page.w//2
            top = d.find("Notepad  -  untitled *").y + 36 + 46  # below title and toolbar
            d.double((left + 70, top))
            d.type("X")
            d.key("ctrl+s")
            d.type("w\n")
            read = lambda: d.home()["Documents/w.txt"]
            self.assertEqual(read(), "alpha X gamma")
            d.drag((left + 6, top), (left + 400, top))
            d.type("Z")
            d.key("ctrl+s")
            self.assertEqual(read(), "Z")
            d.type(" one two three")
            d.key("ctrl+left", "ctrl+backspace", "ctrl+s")
            self.assertEqual(read(), "Z one three")

    def test_greek_and_korean_input(self):
        with Desk() as d:
            d.key("super+n")
            for char in "Καλή":
                d.ask(f"event {1 | 0x1e << 8 | int.from_bytes(char.encode(), 'little') << 32}")
            for key in "dkssud":  # the two-set keys for an-nyeong
                d.ask(f"event {1 | 0x20 << 8 | (512 + ord(key)) << 32}")
            d.key("ctrl+s")
            d.type("greeting\n")
            read = lambda: d.home()["Documents/greeting.txt"]
            self.assertEqual(read(), "Καλή안녕")
            d.key("backspace", "ctrl+s")
            self.assertEqual(read(), "Καλή안")


class Files(unittest.TestCase):
    def folders(self, d):
        """A small tree: Work with two files, and one loose file."""
        d.tree("folder", "/home/Work")
        d.tree("write", "/home/Work/plan.txt", "Ship it")
        d.tree("write", "/home/Work/file 10.txt", "ten")
        d.tree("write", "/home/loose.txt", "alone")
        d.key("super+e")

    def test_create_rename_and_undo(self):
        with Desk() as d:
            self.folders(d)
            d.key("ctrl+shift+n", "ctrl+a")
            d.type("Trips 2026\n")
            self.assertIn("Trips 2026", d.items())
            d.key("enter")  # the new folder is selected
            self.assertIn("This folder is empty", d.texts())
            d.key("ctrl+n", "ctrl+a")
            d.type("route\n")  # gains the usual suffix and opens in Notepad
            self.assertIn("Notepad  -  route.txt", d.texts())
            d.type("North")
            d.key("ctrl+s", "alt+f4", "f2")
            d.type("way\n")
            self.assertEqual(d.home()["Trips 2026/way.txt"], "North")
            d.key("ctrl+z")
            self.assertEqual(d.home()["Trips 2026/route.txt"], "North")
            d.key("backspace", "f2", "ctrl+a")
            d.type("Work\n")  # taken, so the dialog stays
            self.assertIn("That name is already in use.", d.texts())
            d.key("esc")
            self.assertIn("Trips 2026", d.home())

    def test_copy_cut_paste_and_clashes(self):
        with Desk() as d:
            self.folders(d)
            d.item("Work", 2)
            self.assertEqual(d.items(), ["file 10.txt", "plan.txt"])
            d.key("ctrl+a", "ctrl+c", "ctrl+v")  # beside the originals
            self.assertEqual(d.items(), ["file 10 2.txt", "file 10.txt", "plan 2.txt", "plan.txt"])
            d.key("backspace", "ctrl+v")
            self.assertEqual(d.home()["plan.txt"], "Ship it")
            d.tree("write", "/home/plan.txt", "newer")
            d.key("ctrl+v")
            self.assertIn("file 10.txt already exists", d.texts())
            d.click(d.find("Skip", 0))
            self.assertIn("plan.txt already exists", d.texts())
            d.click(d.find("Keep both", 0))
            home = d.home()
            self.assertEqual((home["plan.txt"], home["plan 2.txt"]), ("newer", "Ship it"))
            d.key("ctrl+v")
            d.click(d.find("Replace", 1))  # for every item
            self.assertEqual(d.home()["plan.txt"], "Ship it")
            # Cut moves, and undo moves back.
            d.item("loose.txt")
            d.key("ctrl+x")
            d.item("Work", 2)
            d.key("ctrl+v")
            self.assertEqual(d.home()["Work/loose.txt"], "alone")
            d.key("ctrl+z")
            self.assertEqual(d.home()["loose.txt"], "alone")
            self.assertNotIn("Work/loose.txt", d.home())

    def test_trash_restore_and_empty(self):
        with Desk() as d:
            self.folders(d)
            d.item("Work")
            d.key("delete")
            self.assertNotIn("Work", d.home())
            d.key("ctrl+z")
            self.assertEqual(d.home()["Work/plan.txt"], "Ship it")
            d.item("loose.txt")
            d.click("Delete")
            d.click("Trash")
            self.assertEqual(d.items(), ["loose.txt"])
            d.tree("write", "/home/loose.txt", "another")
            d.item("loose.txt")
            d.click("Restore")  # the old place is taken
            self.assertEqual(d.home()["loose 2.txt"], "alone")
            d.key("alt+left")
            d.item("Work")
            d.key("shift+delete")
            self.assertIn("Delete Work forever?", d.texts())
            d.key("esc")
            self.assertIn("Work", d.home())
            d.key("shift+delete", "enter")
            self.assertNotIn("Work", d.home())
            d.item("loose.txt")
            d.key("delete")
            d.click("Trash")
            d.click("Empty trash")
            d.click("Empty")
            self.assertIn("The trash is empty", d.texts())
            self.assertFalse([p for p in d.home() if p.startswith(".trash/")])

    def test_drag_and_drop(self):
        with Desk() as d:
            self.folders(d)
            row = d.find("loose.txt", 0)
            work = next(x for x in d.labels() if x.text == "Work")
            d.drag(row, (work.x, work.y))
            self.assertEqual(d.home()["Work/loose.txt"], "alone")
            self.assertNotIn("loose.txt", d.home())
            d.key("ctrl+z")
            d.press("ctrl")
            d.drag(d.find("loose.txt", 0), (work.x, work.y))
            d.press("ctrl", down=False)
            self.assertEqual((d.home()["Work/loose.txt"], d.home()["loose.txt"]), ("alone", "alone"))
            side = d.find("Pictures", 0)
            d.drag(d.find("loose.txt", 0), (side.x, side.y))
            self.assertEqual(d.home()["Pictures/loose.txt"], "alone")
            trash = d.find("Trash", 0)
            d.drag(next(x for x in d.labels() if x.text == "Work"), (trash.x, trash.y))
            self.assertNotIn("Work", d.home())
            # A drop outside every target changes nothing.
            before = d.home()
            d.drag(next(x for x in d.labels() if x.text == "Documents" and x.y > 200 and x.x > 400), (640, 560))
            self.assertEqual(d.home(), before)

    def test_navigation(self):
        with Desk() as d:
            self.folders(d)
            d.tree("folder", "/home/Work/Deep")
            d.tree("folder", "/home/Work/Deep/er")
            d.item("Work", 2)
            d.item("Deep", 2)
            d.item("er", 2)
            d.click("Work")  # the path bar
            self.assertIn("plan.txt", d.items())
            d.key("alt+left")
            self.assertIn("This folder is empty", d.texts())
            d.key("alt+left", "alt+left", "alt+left")
            self.assertIn("loose.txt", d.items())
            d.key("alt+right", "alt+right")
            self.assertEqual(d.items(), ["er"])
            d.key("backspace")
            self.assertIn("plan.txt", d.items())
            d.key("ctrl+l", "ctrl+a")
            d.type("~/Work/file 10.txt\n")
            self.assertIn("ten", d.texts())  # selected, with a preview
            d.key("ctrl+l", "ctrl+a")
            d.type("/nowhere\n")
            self.assertIn("There is nothing at that path.", d.texts())
            d.ask("open /home/Work/Deep")
            self.assertEqual(d.items(), ["er"])
            # A deleted folder falls back to the closest one that exists.
            d.tree("remove", "/home/Work")
            self.assertIn("loose.txt", d.items())

    def test_sort_select_and_status(self):
        with Desk() as d:
            for name, size in (("b 10", 1), ("b 9", 3000), ("A", 200)):
                d.ask(f"tree fill\t/home/Pictures/{name}.txt\t{size}")
            d.key("super+e")
            d.item("Pictures", 2)
            self.assertEqual(d.items(), ["A.txt", "b 9.txt", "b 10.txt"])
            d.click(d.find("Size", 0))
            self.assertEqual(d.items(), ["b 10.txt", "A.txt", "b 9.txt"])
            d.click("Size  ^")
            self.assertEqual(d.items(), ["b 9.txt", "A.txt", "b 10.txt"])
            d.click("Name")
            d.item("A.txt")
            d.press("ctrl")
            d.item("b 10.txt")
            d.press("ctrl", down=False)
            self.assertIn("2 of 3 items selected, 201 B", d.texts())
            d.press("shift")
            d.item("b 9.txt")
            d.press("shift", down=False)
            self.assertIn("2 of 3 items selected, 2.9 KB", d.texts())
            d.key("down", "ctrl+a", "delete")
            self.assertEqual(d.items(), [])

    def test_search_names_and_contents(self):
        with Desk() as d:
            self.folders(d)
            d.tree("write", "/home/Work/ledger.txt", "Rent and food")
            d.key("ctrl+f")
            d.type("LEDGER")
            self.assertEqual(d.items(), ["Work/ledger.txt"])
            d.key("ctrl+a")
            d.type("rent AND")
            self.assertEqual(d.items(), ["Work/ledger.txt"])
            d.item("Work/ledger.txt", 2)
            self.assertIn("Notepad  -  ledger.txt", d.texts())
            d.key("alt+f4")
            d.item("Work/ledger.txt")
            d.key("f2")
            d.type("costs\n")
            self.assertIn("Work/costs.txt", d.home())
            d.key("ctrl+f", "ctrl+a")
            d.type("zzz")
            self.assertIn("Nothing matches your search", d.texts())

    def test_pointer_only(self):
        """Every entry of both context menus and the toolbar, without shortcuts."""
        with Desk() as d:
            self.folders(d)
            row = d.place("loose.txt")
            empty = (row.x, row.y + 120)

            def menu(target, action):
                d.click(target, buttons=2)
                d.click(action)
            menu(d.place("loose.txt"), "Duplicate")
            self.assertEqual(d.home()["loose 2.txt"], "alone")
            menu(d.place("loose 2.txt"), "Move to trash")
            self.assertNotIn("loose 2.txt", d.home())
            menu(empty, "Undo")
            self.assertIn("loose 2.txt", d.home())
            menu(d.place("loose 2.txt"), "Delete forever")
            d.click("Delete")
            self.assertNotIn("loose 2.txt", d.home())
            menu(d.place("loose.txt"), "Copy")
            menu(d.place("Work"), "Open")
            menu(empty, "Paste")
            self.assertEqual(d.home()["Work/loose.txt"], "alone")
            menu(d.place("loose.txt"), "Rename")
            d.type("moved")
            d.click("Rename")
            self.assertIn("Work/moved.txt", d.home())
            menu(d.place("moved.txt"), "Cut")
            menu(empty, "Go up")
            menu(empty, "Paste")
            self.assertEqual(d.home()["moved.txt"], "alone")
            menu(empty, "Go back")
            self.assertEqual(d.items(), ["file 10.txt", "plan.txt"])
            menu(empty, "Select all")
            self.assertIn("2 of 2 items selected", " ".join(d.texts()))
            menu(empty, "Details")
            self.assertNotIn("Select an item to see it here", d.texts())
            menu(empty, "Details")
            menu(empty, "New folder")
            d.type("Inner")
            d.click("Create")
            self.assertIn("Work/Inner", d.home())
            menu(empty, "New note")
            d.type("fresh")
            d.click("Create")
            self.assertEqual(d.home()["Work/fresh.txt"], "")
            self.assertIn("Notepad  -  fresh.txt", d.texts())
            d.key("alt+f4")
            menu(empty, "Refresh")
            # The toolbar.
            d.item("plan.txt")
            d.click("Copy")
            d.click("Home")
            d.click("Paste")
            self.assertEqual(d.home()["plan.txt"], "Ship it")
            d.click("Cut")
            d.item("Work", 2)
            d.item("Inner", 2)
            d.click("Paste")
            self.assertEqual(d.home()["Work/Inner/plan.txt"], "Ship it")
            d.click("Rename")
            d.type("done")
            d.click("Rename")
            self.assertIn("Work/Inner/done.txt", d.home())
            d.click("System")
            self.assertIn("settings files", " ".join(d.texts()))

    def test_leaving_the_search(self):
        with Desk() as d:
            self.folders(d)
            everything = d.items()
            d.key("ctrl+f")
            d.type("file 1")
            self.assertEqual(d.items(), ["Work/file 10.txt"])
            field = d.find("file 1", 0)
            d.click((field.x + field.w//2 - 14, field.y))  # the button inside the field
            self.assertEqual(d.items(), everything)
            d.type("loose")
            self.assertEqual(d.items(), ["loose.txt"])
            d.key("esc")
            self.assertEqual(d.items(), everything)
            for leave in ("down", "enter"):
                d.key("ctrl+f")
                d.type("ship")
                d.key(leave, "enter")
                self.assertIn("Notepad  -  plan.txt", d.texts())
                d.key("alt+f4", "ctrl+f", "esc")
                self.assertEqual(d.items(), everything)
            d.key("esc", "w", "enter")  # the second Esc went to the list
            self.assertEqual(d.items(), ["file 10.txt", "plan.txt"])

    def test_settings_and_earlier_versions(self):
        with Desk(files=[NOTE, PLAN]) as d:
            d.key("super+e")
            d.click("System")
            self.assertEqual(d.items(), ["lab", "readme.txt"])
            self.assertIn("2 of 32 settings files   51 of 7,680 bytes", d.texts())
            d.item("readme.txt")
            d.key("delete")
            self.assertEqual(set(d.files()), {"lab"})
            d.click("Earlier versions")
            d.item("readme.txt")
            d.click("Restore")
            self.assertEqual(d.files()["readme.txt"], NOTE[1])
            # Settings and ordinary files copy into each other.
            d.click("System")
            d.item("readme.txt")
            d.key("ctrl+c")
            d.click("Pictures")
            d.key("ctrl+v")
            self.assertEqual(d.home()["Pictures/readme.txt"], NOTE[1])
            # The break after the last line is no part of a setting.
            d.tree("write", "/home/Pictures/web", "MS5VM001 2 2048 live 0\r\n")
            d.click("Pictures")
            d.item("web")
            d.key("ctrl+c")
            d.click("System")
            d.key("ctrl+v")
            self.assertEqual(d.files()["web"], "MS5VM001 2 2048 live 0")
            d.item("lab", 2)
            self.assertEqual(d.log[-1], "log open Virtual Machines")

    def test_damage_is_announced(self):
        with Desk() as d:
            d.tree("write", "/home/a.txt", "one")
            d.ask("damage 256")
            self.assertIn("Your files were repaired at startup. The last change may be missing.", " ".join(d.texts()))
            d.key("super+i")
            d.click("Storage")
            self.assertIn("Repaired. The last change may be missing", d.texts())
            d.ask("damage 256")  # whole again
            self.assertNotIn("Your files", " ".join(d.texts()))
            d.ask("damage everything")
            self.assertIn("Everything is read-only.", " ".join(d.texts()))
            d.key("super+e")
            self.assertIn("The stored data is damaged", " ".join(d.texts()))
            d.key("super+n")
            d.type("still here")
            d.key("ctrl+s")
            d.type("x\n")
            self.assertIn("Save as", d.texts())  # nothing was lost or closed

    def test_keyboard_only(self):
        with Desk() as d:
            self.folders(d)
            d.key("end", "delete", "home")
            self.assertNotIn("loose.txt", d.home())
            d.type("w")  # letters jump to a name
            d.key("enter", "down", "menu", "down", "enter")
            self.assertIn("Notepad  -  file 10.txt", d.texts())

    def test_many_files(self):
        with Desk() as d:
            d.tree("folder", "/home/Pictures/many")
            for i in range(300):
                d.tree("write", f"/home/Pictures/many/file{i}", "x")
            d.key("super+e")
            d.ask("open /home/Pictures/many")
            self.assertEqual(d.items()[:3], ["file0", "file1", "file2"])
            self.assertIn("300 items", d.texts())
            first = d.find("file0", 0)
            for _ in range(200):
                d.pointer(first.x, first.y + 60, wheel=1)
            self.assertIn("file299", d.items())
            d.key("home")
            size = next(label for label in d.labels() if label.text == "1 B")
            lane = size.x + size.w//2 + 154  # right of the date column
            d.drag((lane, first.y), (lane, first.y + 420))
            self.assertIn("file299", d.items())


class Calculator(unittest.TestCase):
    CONTEXT = Context(prec=32, rounding=ROUND_HALF_EVEN, Emax=999, Emin=-999)

    @staticmethod
    def show(value):
        value = Context(prec=16, rounding=ROUND_HALF_EVEN).plus(value)
        if value == 0:
            return "0"
        value = value.normalize()
        high = value.adjusted()
        if high >= 16 or high < -8:
            digits = "".join(map(str, value.as_tuple().digits))
            text = digits[0] + ("." + digits[1:] if len(digits) > 1 else "") + f"e{high}"
            return "-"*value.is_signed() + text
        return f"{value:f}"

    @staticmethod
    def display(d):
        """Everything drawn between the mode tabs and the keys."""
        texts = d.texts()
        start = len(texts) - texts[::-1].index("Programmer")
        second = next(i for i, text in enumerate(texts[start:], start) if text in ("CE", "AND"))
        return texts[start:second-1]

    def test_against_reference_decimal(self):
        rng = random.Random(20)
        operate = {"+": self.CONTEXT.add, "-": self.CONTEXT.subtract,
                   "*": self.CONTEXT.multiply, "/": self.CONTEXT.divide}

        def number():
            whole = str(rng.randrange(10**rng.randrange(1, 9)))
            return whole + ("." + str(rng.randrange(10**6)) if rng.random() < .6 else "")
        with Desk() as d:
            d.key("super")
            d.type("calc\n")
            for _ in range(60):
                parts = [number()]
                total = Decimal(parts[0])
                for _ in range(rng.randrange(1, 4)):
                    op, value = rng.choice("+-*/"), number()
                    if op == "/" and Decimal(value) == 0:
                        value = "7"
                    parts += [op, value]
                    total = operate[op](total, Decimal(value))
                d.key("esc")
                d.type("".join(parts) + "=")
                with self.subTest(expression="".join(parts)):
                    self.assertEqual(self.display(d)[-1], self.show(total))

    def test_operand_rules(self):
        with Desk() as d:
            d.key("super")
            d.type("calc\n")

            def check(result, *steps):
                d.key("esc")
                for step in steps:
                    if step in ("+/-", "x\u00b2", "1/x", "%", "CE"):
                        d.click(step)
                    else:
                        d.type(step)
                with self.subTest(steps=steps):
                    self.assertEqual(self.display(d)[-1], result)
            check("0.3", "0.1+0.2=")
            check("3", "5+3", "+/-", "+1=")
            check("-35", "3", "+/-", "5=")
            check("220", "200+10", "%", "=")
            check("8", "5+-*/+3=")
            check("0.125", "8", "1/x")
            check("29", "20+3", "x\u00b2", "=")
            check("9", "5+7", "CE", "4=")
            check("Cannot divide by zero", "5/0=")
            check("7", "5/0=", "7")
            check("4", "12=", "4")
            check("1e20", "10000000000*10000000000=")
            check("2", "2/3*3=")

    def test_square_root_digits(self):
        with Desk() as d:
            d.key("super")
            d.type("calc\n2")
            square = d.find("x\u00b2")
            step = d.find("8").x - d.find("7").x
            d.click((square.x + step, square.y))
            self.assertEqual(self.display(d)[-1], "1.414213562373095")

    def test_programmer_mode(self):
        with Desk() as d:
            d.key("super")
            d.type("calc\n")
            d.click("Programmer")
            d.click("HEX")
            d.type("ff&3c=")
            self.assertEqual(self.display(d)[-8:], ["HEX", "3C", "DEC", "60", "OCT", "74", "BIN", "111100"])
            d.click("Clear")
            d.click("NOT")
            self.assertIn("18446744073709551615", self.display(d))
            d.type("+2=")  # wraps like the processor does
            self.assertEqual(self.display(d)[-7::2], ["1"]*4)
            d.click("DEC")
            d.type("9/0=")
            self.assertEqual(self.display(d)[0], "Cannot divide by zero")
            d.type("8")
            self.assertEqual(self.display(d)[-8:], ["HEX", "8", "DEC", "8", "OCT", "10", "BIN", "1000"])


class Machines(unittest.TestCase):
    def open(self, d):
        d.key("super")
        d.type("virtual\n")

    def test_plan_lifecycle(self):
        with Desk(files=[PLAN]) as d:
            self.open(d)
            self.assertIn("Hardware virtualization is not visible here", d.texts())
            d.click("New machine")
            d.type("my lab")
            self.assertTrue(any("Names use letters" in t for t in d.texts()))
            d.key("ctrl+a")
            d.type("LAB\n")  # same plan name in another case
            self.assertNotIn("LAB", d.files())
            d.key("ctrl+a")
            d.type("web")
            d.click("Fixed")
            d.key("tab", "right", "tab", "right", "tab", "left")
            d.click("Save plan")
            self.assertEqual(d.files()["web"], "MS5VM001 4 8192 fixed 32768")
            d.click("Edit")
            d.key("ctrl+a")
            d.type("web2")
            d.click("Installer")
            d.click("Save plan")
            self.assertEqual(d.files(), dict([PLAN, ("web2", "MS5VM001 4 8192 install 65536")]))
            d.click("Edit")
            d.click("Live ISO")
            d.click("Save plan")
            self.assertEqual(d.files()["web2"], "MS5VM001 4 8192 live 0")
            self.assertIn("No disk image", d.texts())
            d.click("Delete")
            d.click("Delete")
            self.assertEqual(d.files(), dict([PLAN]))

    def test_unsafe_plans_stay_out_of_the_list(self):
        bad = ["MS5VM001 0 4096 fixed 1", "MS5VM001 2 4096 fixed 0", "MS5VM001 2 100 fixed 9",
               "MS5VM001 2 4096 install 9", "MS5VM001 2 4096 live 9", "MS5VM001 2 4096 raw 9",
               "MS5VM001 2 4096 fixed 9 x", "MS5VM001 2 4096 fixed 262145"]
        with Desk(files=[(f"bad{i}", text) for i, text in enumerate(bad)]) as d:
            self.open(d)
            self.assertIn("No machines yet", d.texts())

    def test_files_opens_the_chosen_plan(self):
        with Desk(files=[PLAN, ("web", "MS5VM001 2 2048 live 0")]) as d:
            d.key("super+e")
            d.click("System")
            d.item("web", 2)
            self.assertEqual(d.log[-1], "log open Virtual Machines")
            self.assertIn("Stopped   Live ISO plan", d.texts())

    def test_registry_button_types_the_command(self):
        with Desk(files=[PLAN]) as d:
            self.open(d)
            d.click("Registry")
            self.assertEqual(d.ask("keys"), [f"keys {[*b'vm registry', 13]}"])


class Settings(unittest.TestCase):
    def test_changes_apply_and_persist(self):
        with Desk() as d:
            d.key("super+i")
            d.click("150%")
            d.click("Phases")
            d.click("High contrast")
            d.pointer(*d.spot("Desktop icons"), wheel=20)  # the page is taller than the window
            d.click("Seconds in the clock")
            self.assertIn("14:05:09", d.texts())
            d.click("Pointer")
            slider = d.find("Pointer speed")
            d.click((slider.x + slider.w//2 + 200, slider.y))
            d.click("Swap buttons")
            d.click("Save settings", buttons=2)  # the buttons are swapped now
            saved = d.files()["desktop.cfg"]
        self.assertRegex(saved, r"^MS5DESKTOP1 wallpaper=2 scale=150 contrast=1 speed=\d+ swap=1 seconds=1 icons=1 start=0$")
        with Desk(files=[("desktop.cfg", saved)]) as d:
            texts = d.texts()
            self.assertIn("14:05:09", texts)
            self.assertNotIn("Try these first", texts)  # Welcome is for new users

    def test_size_changes_keep_windows_on_screen(self):
        with Desk() as d:
            d.key("super+i")
            before = d.find("Save settings")
            for size in ("150%", "200%", "125%", "100%"):
                d.click(size)
                d.click("Save settings")  # an off-screen button raises an error
            after = d.find("Save settings")
            self.assertLessEqual(max(abs(before.w-after.w), abs(before.h-after.h)), 1)

    def test_windows_return_to_their_place(self):
        with Desk() as d:
            d.key("super+e", "super+n", "super+up", "super+i")
            before = d.labels()
            for size in ("150%", "200%", "125%", "100%"):
                d.click(size)
            self.assertEqual(d.labels(), before)
            # A window that moved in between keeps its new place instead.
            d.click("125%")
            d.drag("Settings", (420, 60))
            place = d.find("Interface size")
            d.click("Akane")  # a picture does not move windows, even one that reaches past the edge
            self.assertEqual(d.find("Interface size"), place)
            d.drag("Settings", (420, 22))  # the window is as tall as the display
            place = d.find("Interface size")
            d.click("100%")
            self.assertNotIn(d.find("Interface size"), before)
            d.click("125%")
            self.assertEqual(d.find("Interface size"), place)

    def test_programs_run_in_the_terminal(self):
        with Desk() as d:
            d.key("super+e")
            d.item("Programs", 2)
            for name, system in (("hello-linux", "Linux"), ("hello-macos", "macOS"), ("hello-windows.exe", "Windows")):
                d.item(name)
                self.assertIn(f"Program for {system}", d.texts())
                d.item(name, 2)
                self.assertEqual(d.log[-1], "log open Terminal")
                self.assertEqual(d.ask("keys"), [f"keys {[*f'run /home/Programs/{name}'.encode(), 13]}"])
                d.key("alt+f4")
            d.tree("write", "/home/MZ notes.txt", "MZ is not always a program")
            d.key("backspace")
            d.item("MZ notes.txt", 2)
            self.assertEqual(d.log[-1], "log edit /home/MZ notes.txt")

    def test_backgrounds(self):
        with TemporaryDirectory() as folder, Desk() as d:
            image = Path(folder)/"screen.ppm"

            def corner():
                """The display without icons, windows and the taskbar."""
                d.shot(image)
                rows, w = image.read_bytes().split(b"255\n", 1)[1], d.size[0]
                return b"".join(rows[(y*w + 1010)*3:(y*w + w)*3] for y in range(700))
            d.key("alt+f4", "super+i")
            seen = {}
            for name in ("Tsukiyo", "Akane", "Mikazuki", "Dragon", "Phases", "Circle", "Plain black"):
                d.click(name)
                d.pointer(700, 20)
                seen[name] = corner()
            self.assertEqual(len(set(seen.values())), 7)
            # The hour picks the character: 14:05 now, then 15:00 and 16:00.
            d.click("Every hour")
            d.pointer(700, 20)
            for hour, name in ((14, "Mikazuki"), (15, "Tsukiyo"), (16, "Akane")):
                d.ask(f"clock {hour} 0")
                d.wait(40)
                self.assertEqual(corner(), seen[name], hour)
            d.click("Plain black")
            d.click("Save settings")
            self.assertRegex(d.files()["desktop.cfg"], r" wallpaper=3 ")

    def test_next_background(self):
        with Desk() as d:
            d.key("alt+f4")
            for name in ("Akane", "Mikazuki", "Every hour", "Dragon", "Circle", "Phases", "Plain black", "Tsukiyo"):
                d.click((600, 500), buttons=2)
                d.click("Next background")
                self.assertIn(f"Background: {name}. Settings can keep it.", d.texts())

    def test_damaged_settings_are_ignored(self):
        for text in ("MS5DESKTOP1 scale=99", "MS5DESKTOP1 wallpaper=9", "MS5DESKTOP1 speed=0",
                     "MS5DESKTOP1 contrast=2", "MS5DESKTOP1 other=1", "MS5DESKTOP1 seconds",
                     "MS5DESKTOP2 seconds=1", "MS5DESKTOP1 seconds=1 scale=0100x"):
            with self.subTest(text=text), Desk(files=[("desktop.cfg", text)]) as d:
                self.assertIn("14:05", d.texts())

    def test_small_displays_offer_only_sizes_that_fit(self):
        with Desk(800, 600, files=[config(scale=200)]) as d:
            d.key("super+i")
            texts = d.texts()
            self.assertIn("125%", texts)
            self.assertNotIn("150%", texts)

    def test_every_control_is_reachable_with_tab(self):
        with Desk(files=[config(scale=200)]) as d:
            d.key("super+i")
            seen = set()
            for _ in range(16):
                d.key("tab")
                seen |= {t for t in d.texts() if t in ("Desktop icons", "Seconds in the clock", "High contrast")}
            self.assertEqual(len(seen), 3)

    def test_keyboard_layout_choice(self):
        with Desk() as d:
            d.key("super+i")
            d.click("Keyboard")
            d.click("Greek")
            self.assertIn("GR", d.texts())

    def test_open_settings_follow_changes_made_elsewhere(self):
        with Desk() as d:
            d.key("super+i")
            for seconds in ("14:05:", "14:05"):
                d.click((1192, 777))  # the clock in the taskbar
                self.assertTrue(any(text.startswith(seconds) for text in d.texts()))
            d.click("Keyboard")
            d.ask("layout 3")
            d.wait(40)
            self.assertIn("GR", d.texts())  # reading the display also checks it

    def test_colors_meet_contrast_targets(self):
        def light(color):
            parts = [(color >> shift & 255)/255 for shift in (16, 8, 0)]
            r, g, b = (p/12.92 if p <= .03928 else ((p+.055)/1.055)**2.4 for p in parts)
            return .2126*r + .7152*g + .0722*b

        def ratio(a, b):
            high, low = sorted((light(a), light(b)), reverse=True)
            return (high + .05)/(low + .05)
        source = (ROOT/"desktop/ui.rs").read_text(encoding="utf-8")
        for name, body, muted in (("NIGHT", 7, 4.5), ("CONTRAST", 15, 15)):
            block = source.split(f"const {name}: Colors", 1)[1].split("};", 1)[0]
            colors = {k: int(v, 16) for k, v in re.findall(r"(\w+): rgba?\(0x([0-9a-f]{6})", block)}
            for under in ("base", "side", "raised", "field"):
                self.assertGreaterEqual(ratio(colors["text"], colors[under]), body, under)
                self.assertGreaterEqual(ratio(colors["muted"], colors[under]), muted, under)
                self.assertGreaterEqual(ratio(colors["focus"], colors[under]), 3, under)
            self.assertGreaterEqual(ratio(colors["text"], colors["select"]), 4.5)
            self.assertGreaterEqual(ratio(colors["on_accent"], colors["accent"]), 4 if name == "NIGHT" else 7)


class Dialogs(unittest.TestCase):
    """Every question can be left without any effect."""

    def leave(self, prepare, title):
        for way in ("esc", "Cancel"):
            with self.subTest(title=title, way=way), Desk() as d:
                d.tree("folder", "/home/Work")
                d.tree("write", "/home/Work/plan.txt", "Ship it")
                d.tree("write", "/home/plan.txt", "newer")
                d.tree("move", "/home/Documents/Shell commands.txt", "/home/.trash/Shell commands.txt")
                prepare(d)
                # Some titles are also the name of a button in the window.
                shown, home, files = d.texts().count(title), d.home(), d.files()
                self.assertGreater(shown, 0)
                if way == "esc":
                    d.key("esc")
                else:
                    d.click("Cancel")
                self.assertLess(d.texts().count(title), shown)
                self.assertEqual((d.home(), d.files()), (home, files))

    def test_files(self):
        def select(d):
            d.key("super+e")
            d.item("plan.txt")

        def clash(d, *keys):
            select(d)
            d.key(*keys)
            d.click("Work")  # names in the sidebar are other ones
            d.item("Work", 2)
            d.key("ctrl+v")
        self.leave(lambda d: (d.key("super+e", "ctrl+shift+n"), d.type("x")), "New folder")
        self.leave(lambda d: (d.key("super+e", "ctrl+n"), d.type("x")), "New note")
        self.leave(lambda d: (select(d), d.key("f2"), d.type("x")), "Rename")
        self.leave(lambda d: (select(d), d.key("shift+delete")), "Delete plan.txt forever?")
        self.leave(lambda d: (select(d), d.click("Trash"), d.click("Empty trash")), "Empty the trash?")
        for keys in ("ctrl+c", "ctrl+x"):
            self.leave(lambda d: clash(d, keys), "plan.txt already exists")

    def test_notes(self):
        def note(d, *keys):
            d.ask("open /home/plan.txt")
            d.key("ctrl+end")
            d.type("!")
            d.key(*keys)

        def changed(d):
            note(d)
            d.tree("write", "/home/plan.txt", "changed elsewhere")
            d.key("ctrl+s")

        def replace(d):
            note(d, "ctrl+shift+s", "ctrl+a")
            d.type("Work/plan.txt\n")
        self.leave(lambda d: note(d, "ctrl+shift+s"), "Save as")
        self.leave(lambda d: d.key("super+n", "ctrl+o"), "Open")
        self.leave(lambda d: note(d, "alt+f4"), "Save changes to plan.txt?")
        self.leave(lambda d: note(d, "ctrl+n"), "Save changes to plan.txt?")
        self.leave(changed, "plan.txt changed on disk")
        self.leave(replace, "Replace plan.txt?")

    def test_machines_and_power(self):
        def plans(d):
            d.ask("store lab MS5VM001 4 8192 dynamic 65536")
            d.key("super")
            d.type("virtual\n")
        self.leave(lambda d: (plans(d), d.row("lab"), d.key("delete")), "Delete plan lab?")
        self.leave(lambda d: (plans(d), d.click("New machine")), "New machine")
        self.leave(lambda d: (d.key("super"), d.click("Shut down")), "Leave ms5linux?")


class Windows(unittest.TestCase):
    def title(self, d, name):
        return next(label for label in reversed(d.labels()) if label.text.startswith(name))

    def test_drag_snap_and_restore(self):
        with Desk() as d:
            d.key("super+e")
            start = self.title(d, "Files")
            d.drag("Files", (start.x + 130, start.y + 60))
            moved = self.title(d, "Files")
            self.assertEqual((moved.x - start.x, moved.y - start.y), (130, 60))
            d.drag((moved.x, moved.y), (0, 300))
            left = self.title(d, "Files")
            self.assertLess(left.x, 330)
            self.assertEqual(left.y, 18)
            d.drag((left.x, left.y), (left.x + 300, 200))
            loose = self.title(d, "Files")
            self.assertEqual(loose.w, start.w)
            d.drag((loose.x, loose.y), (640, 0))
            full = self.title(d, "Files")
            self.assertEqual(full.w, 1280 - 38 - 140)
            d.double("Files")
            self.assertEqual(self.title(d, "Files").w, start.w)

    def test_resize_respects_the_smallest_size(self):
        with Desk() as d:
            d.key("super+e")
            title = self.title(d, "Files")
            corner = (title.x + title.w//2 + 140 - 2, title.y + 18 + 470 - 2)
            d.drag(corner, (title.x - 300, title.y + 20))
            self.assertEqual(self.title(d, "Files").w, 560 - 178)
            d.drag((title.x - title.w//2 - 38 + 1, title.y + 100), (10, title.y + 100))
            self.assertGreater(self.title(d, "Files").w, 560)

    def test_switch_minimize_and_show_desktop(self):
        with Desk() as d:
            d.key("super+e", "super+i", "alt+tab")
            self.assertEqual(self.title(d, "Files").text, "Files")
            d.press("alt")
            d.key("tab", "tab")
            d.press("alt", down=False)
            d.type("x")  # goes to the third window, which ignores it
            d.key("super+d")
            self.assertNotIn("Wallpaper", d.texts())
            d.key("super+d")
            self.assertIn("Wallpaper", d.texts())

    def test_taskbar_menu_and_power(self):
        with Desk() as d:
            d.click((87, 777))
            self.assertEqual(d.log[-1], "log open Files")
            d.click((87, 777))
            self.assertNotIn("New folder", d.texts())
            d.click((87, 777))
            self.assertIn("New folder", d.texts())
            d.click((28, 777))
            d.type("note")
            d.key("enter")
            self.assertEqual(d.log[-1], "log open Notepad")
            d.click((28, 777))
            d.click("Shut down")
            self.assertIn("Leave ms5linux?", d.texts())
            d.click("Cancel")
            self.assertNotIn("Leave ms5linux?", d.texts())
            d.click((28, 777))
            d.click("Shut down")
            d.key("enter")
            self.assertEqual(d.log[-2:], ["log shut down", "exit 0"])

    def test_menu_finds_windows_by_name_and_description(self):
        with Desk() as d:
            for typed, name in (("task", "Task Manager"), ("monitor", "Task Manager"), ("MEMORY", "Task Manager"),
                                ("calc", "Calculator"), ("wallpaper", "Settings"), ("shell", "Terminal")):
                d.key("super")
                d.type(typed + "\n")
                self.assertEqual(d.log[-1], f"log open {name}", typed)

    def test_task_manager_lists_and_ends_programs(self):
        with Desk() as d:
            d.key("alt+f4", "ctrl+shift+esc")
            self.assertEqual(d.log[-1], "log open Task Manager")
            self.assertIn("No programs. Start one in Terminal.", d.texts())
            d.ask("task 101 12 1 python3")
            d.ask("task 102 3 0 busybox")
            # One that was paused with Ctrl+Z.
            d.ask("task 103 5 2 vim")
            d.wait(70)
            texts = d.texts()
            for text in ("python3", "12 MB  Running", "busybox", "3.0 MB  Waiting", "vim", "5.0 MB  Paused"):
                self.assertIn(text, texts)
            # Nothing is selected, so the button does nothing.
            d.click("End task")
            self.assertFalse([line for line in d.log if line.startswith("log end")])
            d.click("busybox")
            d.click("End task")
            self.assertEqual(d.log[-1], "log end 102")
            d.wait(70)
            self.assertNotIn("busybox", d.texts())
            self.assertIn("python3", d.texts())
            # Both words find the window in the launch menu.
            for word in ("task", "monitor"):
                d.key("alt+f4", "super")
                d.type(word + "\n")
                self.assertEqual(d.log[-1], "log open Task Manager")
            # More programs than rows end in a count.
            for number in range(103, 120):
                d.ask(f"task {number} 1 0 sleep")
            d.wait(70)
            self.assertTrue(any(text.startswith("and ") and text.endswith(" more") for text in d.texts()), d.texts())

    def test_context_menu_and_console(self):
        with Desk() as d:
            for entry, log in (("New note", "Notepad"), ("Browse files", "Files"), ("Open terminal", "Terminal"),
                               ("Desktop settings", "Settings"), ("Task manager", "Task Manager")):
                d.click((1200, 720), buttons=2)
                d.click(entry)
                self.assertEqual(d.log[-1], "log open " + log)
                d.key("alt+f4")
            for entry, title in (("Read the guide", "Notepad  -  Getting started.txt"), ("Terminal", "Terminal")):
                d.click(entry)
                self.assertIn(title, d.texts())
                d.key("alt+f4")
            for section in ("About", "Appearance", "Storage"):
                d.key("super+i")
                d.click(section)
            d.click("Open trash")
            self.assertIn("The trash is empty", d.texts())
            d.key("super+i")
            d.click("Open Files")
            self.assertIn("Documents", d.items())
            d.key("super+d")
            d.click((1000, 700), buttons=2)
            d.click("Full-screen console")
            self.assertEqual(d.log[-1], "exit 1")
            d.click((1000, 700), buttons=2)
            d.key("up", "up", "enter")
            self.assertIn(d.log[-1], ("log open Settings", "log open Task Manager", "log open Terminal"))

    def test_windows_change_under_a_resting_pointer(self):
        with Desk() as d:
            d.key("super+e")
            row = d.place("Documents")
            for chord in ("alt+f4", "super+e", "super+down", "super+e", "super+d", "super+d", "super+right", "super+left"):
                d.pointer(row.x, row.y)
                d.key(chord)
                d.labels()
                d.pointer(1270, 20)  # no highlight may stay behind
                d.labels()
            # A preview over the taskbar disappears with its window.
            for other in ("super+e", "super+n"):
                d.key("super+n", other)
                d.pointer(137, 777)
                d.labels()
                d.key("alt+f4")
                d.labels()
                d.pointer(1270, 20)
            d.key("super+e")
            # A menu or dialog that a key closes uncovers a row in the same way.
            for keys in (["esc"], ["f2", "esc"], ["shift+delete", "esc"]):
                d.item("Documents", buttons=2)
                d.key(*keys)
                d.key("esc")
                d.labels()
                d.pointer(1270, 20)
                d.labels()
            # Keys choose in a menu, wherever the pointer happens to rest.
            d.key("super+n")
            d.pointer(640, 400)
            d.press("alt")
            d.key("tab")
            d.press("alt", down=False)
            texts = d.texts()  # the front window is drawn last
            self.assertLess(texts.index("Notepad  -  untitled"), texts.index("Search names and text"))

    def test_every_window_fits_small_displays(self):
        for size in ((640, 480), (800, 600)):
            with Desk(*size) as d:
                for name in ("files", "notepad", "terminal", "virtual", "calculator", "settings", "monitor"):
                    d.key("super")
                    d.type(name + "\n")
                    for label in d.labels():
                        self.assertTrue(-60 <= label.y <= size[1] + 60, label)

    def test_relative_motion_reaches_every_edge(self):
        with Desk() as d:
            for _ in range(40):
                d.nudge(90, -90)
            for _ in range(40):
                d.nudge(-90, 90)
            for _ in range(28):  # slow motion maps one count to one pixel
                d.nudge(1, 0)
            d.ask(f"event {3 | 1 << 8}")
            d.ask("event 3")
            self.assertIn("Type to search", d.texts())


class Terminal(unittest.TestCase):
    def test_keys_reach_the_shell(self):
        with Desk() as d:
            d.key("super+t")
            d.type("ls -a\n")
            d.key("up", "left", "home", "end", "delete", "backspace", "esc", "tab", "ctrl+u", "f5")
            # Keys that are no letters travel as 0x300 plus their number.
            codes = [*b"ls -a", 13, 0x301, 0x304, 0x305, 0x306, 0x308, 8, 27, 9, 21, 7]
            self.assertEqual(d.ask("keys"), [f"keys {codes}"])
            # Programs that page through text get these keys too.
            d.key("pageup", "pagedown", "insert", "down", "right", "menu")
            self.assertEqual(d.ask("keys"), [f"keys {[0x309, 0x30a, 0x307, 0x302, 0x303]}"])
            d.key("alt+tab", "super+t", "ctrl+v")
            self.assertEqual(d.ask("keys"), ["keys []"])

    def test_paste_and_output(self):
        with Desk() as d:
            d.key("super+n")
            d.type("echo hi\nsecond")
            d.key("ctrl+a", "ctrl+c", "super+t", "ctrl+v")
            self.assertEqual(d.ask("keys"), [f"keys {[*b'echo hi']}"])
            d.ask("print \\nnew output line")
            self.assertGreater(d.pixels, 100_000)
            d.labels()

    def window(self, d, image):
        """How many points of the front window have each color."""
        d.shot(image)
        data, (x, y, w, h) = image.read_bytes().split(b"255\n", 1)[1], d.front()
        count = Counter()
        for row in range(y, y + h):
            line = data[(row*d.size[0] + x)*3:(row*d.size[0] + x + w)*3]
            count.update(line[at:at+3].hex() for at in range(0, len(line), 3))
        return count

    def test_programs_draw_with_colors_and_frames(self):
        with TemporaryDirectory() as folder, Desk() as d:
            image = Path(folder)/"screen.ppm"
            d.key("super+t")
            before = self.window(d, image)
            green, blue, yellow = "8fb89a", "7f96bd", "f0dcae"
            self.assertEqual([before[green], before[blue], before[yellow]], [0, 0, 0])
            # Two full blocks in green, four cells of blue paper, and a frame
            # in bright yellow whose lines meet.
            d.ask("program \\e[32m\u2588\u2588\\e[0m \\e[44m    \\e[0m\\n"
                  "\\e[1;33m\u250c\u2500\u2500\u2510\\n\u2514\u2500\u2500\u2518\\e[0m\\n")
            # They follow the prompt in the second row. The frame is below.
            self.assertEqual([d.ask(f"look {x} 1") for x in (5, 8, 11)], [["look 3 0"], ["look 0 5"], ["look 0 5"]])
            self.assertEqual(d.ask("look 1 2"), [f"look {12 | 0x40} 0"])
            after = self.window(d, image)
            cell = after[green]//2
            self.assertGreater(cell, 100)
            self.assertEqual(after[blue], 4*cell)
            # Both rows of the frame: two corners with two arms, two lines from edge to edge.
            self.assertGreater(after[yellow], 0)
            self.assertEqual(after[yellow] % 2, 0)
            d.labels()
            # Underlined and swapped letters, and letters drawn with a set of signs.
            d.ask("program \\e[4munder\\e[24m \\e[7m swapped \\e[27m \\e(0lqk\\e(B\\n")
            self.assertIn("under  swapped  \u250c\u2500\u2510", [line[4:] for line in d.ask("grid")])
            self.assertGreater(self.window(d, image)["eae6e9"], after["eae6e9"] + 5*cell)
            d.labels()
            # High contrast shows colored cells black on white.
            d.key("super+i")
            d.click("High contrast")
            d.key("alt+f4")
            plain = self.window(d, image)
            self.assertEqual([plain[green], plain[blue], plain[yellow]], [0, 0, 0])
            self.assertGreaterEqual(plain["ffffff"], 4*cell)
            d.labels()

    def test_a_program_takes_the_whole_screen_and_gives_it_back(self):
        with TemporaryDirectory() as folder, Desk() as d:
            image = Path(folder)/"screen.ppm"
            d.key("super+t")
            rows = lambda: [line[4:] for line in d.ask("grid")]
            before, crimson = rows(), self.window(d, image)["bf2e43"]
            # An editor: the second screen, no cursor, a status line at the bottom.
            d.ask("program \\e[?1049h\\e[H\\e[2J\\e[?25lfirst line\\e[2;1H~\\e[3;1H~\\e[5;1H\\e[7m notes.txt \\e[m")
            self.assertEqual(rows()[:5], ["first line", "~", "~", "", " notes.txt"])
            # The mark of the prompt and the cursor are gone, and with them
            # most of the crimson in the window.
            self.assertLess(self.window(d, image)["bf2e43"], crimson//2)
            d.labels()
            # It asks where the cursor is, and the answer arrives as typed keys.
            d.ask("keys")
            d.ask("program \\e[4;7H\\e[6n")
            self.assertEqual(d.ask("keys"), [f"keys {[*b'\x1b[4;7R']}"])
            # The window changes its size while the program draws.
            d.key("super+up")
            d.ask("program \\e[H\\e[2Jwide")
            self.assertEqual(rows()[0], "wide")
            d.key("super+down")
            d.ask("program \\e[?25h\\e[?1049l")
            self.assertEqual(rows(), before)
            d.labels()
            # A program that ends without tidying up leaves no trace either.
            d.ask("program \\e[?1049h\\e[?25l\\e[41mstuck\\e[")
            d.ask("calm")
            self.assertEqual(rows(), before)
            self.assertEqual(self.window(d, image)["bf2e43"], crimson)
            d.labels()

    def test_rows_that_scrolled_away_come_back(self):
        with TemporaryDirectory() as folder, Desk() as d:
            image = Path(folder)/"screen.ppm"
            d.key("super+t")
            rows = lambda: [line[4:] for line in d.ask("grid")]
            view = lambda: [int(n) for n in d.ask("view")[0].split()[1:]]
            x, y, w, h = d.front()
            middle = (x + w//2, y + h//2)
            height = len(rows())
            # Nothing scrolled away yet: the wheel changes nothing and there is no bar.
            d.pointer(*middle, wheel=-1)
            self.assertEqual(view(), [0, 0])
            bar = self.window(d, image)["2b2930"]
            d.ask("print " + "".join(f"line {n}\\n" for n in range(100)) + "ms5> ")
            back, past = view()
            self.assertEqual((back, rows()[-2:]), (0, ["line 99", "ms5>"]))
            self.assertGreater(past, 60)
            last = rows()
            # Now the bar stands at the right edge, at its lower end.
            self.assertGreater(self.window(d, image)["2b2930"], bar + 20)
            d.labels()
            # The wheel goes three rows back at a time, and forth again.
            d.pointer(*middle, wheel=-1)
            self.assertEqual((view()[0], rows()[3:]), (3, last[:-3]))
            self.assertEqual(rows()[-1], "line 97")
            d.labels()
            d.pointer(*middle, wheel=-2)
            self.assertEqual(view()[0], 9)
            d.pointer(*middle, wheel=1)
            self.assertEqual(view()[0], 6)
            # New output leaves the rows where someone reads them.
            seen = rows()
            d.ask("print \\nmore\\nms5> ")
            self.assertEqual((view()[0], rows()), (8, seen))
            d.labels()
            # Shift with Page Up goes a page back, and stops at the oldest row.
            d.key("shift+pageup")
            self.assertEqual(view()[0], 8 + height - 1)
            for _ in range(8):
                d.key("shift+pageup")
            back, past = view()
            self.assertEqual((back, rows()[0]), (past, "MS5 test console"))
            d.key("shift+pagedown")
            self.assertEqual(view()[0], past - (height - 1))
            d.labels()
            # Whoever types sees the prompt again. The keys reach the shell.
            d.ask("keys")
            d.type("ls")
            self.assertEqual((view()[0], d.ask("keys")), (0, [f"keys {[*b'ls']}"]))
            self.assertEqual(rows()[-1], "ms5> ls")
            d.labels()
            # The bar can be dragged to the top. The oldest rows show.
            lane = (x + w - 6, y + h - 30)
            d.pointer(*lane)
            d.pointer(*lane, 1)
            d.pointer(lane[0], y + 44, 1)
            d.pointer(lane[0], y + 44)
            self.assertEqual(view()[0], view()[1])
            d.labels()
            # Another size of the window shows the screen again.
            d.key("super+up")
            self.assertEqual(view()[0], 0)
            d.key("super+down")
            # The shell clears the rows that scrolled away with the screen.
            d.ask("print \\e[H\\e[2J\\e[3Jms5> ")
            self.assertEqual((view(), rows()[0]), ([0, 0], "ms5>"))
            d.labels()

    def test_the_wheel_presses_arrows_for_a_program_with_the_whole_window(self):
        with Desk() as d:
            d.key("super+t")
            x, y, w, h = d.front()
            d.ask("print " + "".join(f"line {n}\\n" for n in range(60)) + "ms5> ")
            d.ask("program \\e[?1049h\\e[H\\e[2Jpager")
            d.ask("keys")
            d.pointer(x + w//2, y + h//2, wheel=-1)
            self.assertEqual(d.ask("keys"), ["keys [769, 769, 769]"])
            d.pointer(x + w//2, y + h//2, wheel=1)
            self.assertEqual(d.ask("keys"), ["keys [770, 770, 770]"])
            # The rows of the shell do not move meanwhile, and the page keys go to the program.
            self.assertEqual(d.ask("view")[0].split()[1], "0")
            d.key("shift+pageup")
            self.assertEqual((d.ask("view")[0].split()[1], d.ask("keys")), ("0", ["keys [777]"]))
            d.ask("program \\e[?1049l")
            d.pointer(x + w//2, y + h//2, wheel=-1)
            self.assertEqual((d.ask("view")[0].split()[1], d.ask("keys")), ("3", ["keys []"]))
            d.labels()

    def test_help_fits_the_window(self):
        with Desk() as d:
            d.key("super+t")
            d.labels()
            # The text takes 27 rows of 80 columns between two prompts.
            self.assertGreaterEqual(len(d.ask("grid")), 29)

    def test_grid_follows_the_window(self):
        with Desk() as d:
            d.key("super+t", "super+up")
            d.ask("print cat long\\n" + "0123456789"*13 + "\\nms5> ")
            d.labels()
            d.key("super+down")  # from 139 back to 80 columns
            rows = [line[4:] for line in d.ask("grid")]
            at = rows.index("ms5> cat long")
            self.assertEqual(rows[at+1:at+4], ["0123456789"*8, "0123456789"*5, "ms5>"])
            d.labels()


class Endurance(unittest.TestCase):
    """Random input must never crash, hang or leave stale pixels."""
    CASES = (
        (1, 1280, 800, [NOTE, PLAN]),
        (2, 800, 600, [NOTE, PLAN, config(scale=125)]),
        (3, 1280, 1024, [NOTE, config(scale=200, contrast=1)]),
        (4, 640, 480, [NOTE, PLAN, config(wallpaper=2)]),
    )

    def play(self, seed, width, height, files, steps=900, trace=None):
        rng = random.Random(seed)
        keys = ["enter", "esc", "tab", "up", "down", "left", "right", "home", "end", "pageup", "pagedown",
                "delete", "backspace", "super", "shift+tab", "alt+tab", "alt+f4", "ctrl+esc", "menu",
                *(f"super+{k}" for k in ("left", "right", "up", "down", "d", "e", "t", "n", "i")),
                *(f"ctrl+{k}" for k in "acvxzysnofhdl"), "ctrl+shift+n", "alt+left", "f2", "shift+down", "shift+delete"]
        with Desk(width, height, files=files) as d:
            for step in range(steps):
                kind = rng.random()
                x, y = rng.randrange(width), rng.randrange(height)
                if kind < .3:
                    d.key(rng.choice(keys))
                elif kind < .45:
                    d.type("".join(rng.choice("abc 129.+-*/=\n;'[]") for _ in range(rng.randrange(1, 6))))
                elif kind < .75:
                    d.click((x, y), buttons=rng.choice((1, 1, 1, 2)), times=rng.choice((1, 1, 2)))
                elif kind < .85:
                    d.drag((x, y), (rng.randrange(width), rng.randrange(height)), steps=3)
                elif kind < .93:
                    d.pointer(x, y, wheel=rng.choice((-2, -1, 1, 2)))
                elif kind < .97:
                    d.wait(rng.randrange(1, 400))
                else:
                    d.ask(rng.choice(("print line of output\\n", "calm", "program \\e[?1049l",
                                      "program \\e[1;31mred\\e[0m \\e[44m paper \\e[m \u2554\u2550\u2557\\n",
                                      "program \\e[?1049h\\e[2J\\e[3;3H\\e[7m whole \\e[m\\e[?25l")))
                if step % 9 == 0:
                    if trace:
                        trace(d, step)
                    d.labels()

    def test_random_input(self):
        with ThreadPoolExecutor(len(self.CASES)) as pool:
            for case, job in [(case, pool.submit(self.play, *case)) for case in self.CASES]:
                with self.subTest(seed=case[0]):
                    job.result()


if __name__ == "__main__":
    unittest.main()
