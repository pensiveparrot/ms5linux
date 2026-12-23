"""Use the desktop as a person would, on the build host with overflow checks on.

Every `labels` call also compares the display with a full repaint, so a missed
repaint fails whichever test touches it."""
from concurrent.futures import ThreadPoolExecutor
from decimal import ROUND_HALF_EVEN, Context, Decimal
import random
import re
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
            d.type("list.txt\n")
            self.assertEqual(d.files(), {"list.txt": f"Milk{BREAK}Eggs & \"tea\""})
            texts = d.texts()
            self.assertIn("Notepad  -  list.txt", texts)
            self.assertTrue(any(t.endswith("UTF-8   Saved") for t in texts))
            d.key("alt+f4", "super+e")
            d.row("list.txt", times=2)
            self.assertIn("Notepad  -  list.txt", d.texts())
            d.key("ctrl+end")
            d.type("!")
            d.key("ctrl+s")
            self.assertEqual(d.files()["list.txt"], f"Milk{BREAK}Eggs & \"tea\"!")

    def test_undo_redo_and_clipboard(self):
        with Desk() as d:
            d.key("super+n")
            d.type("one two")
            d.key("ctrl+a", "ctrl+c", "end", "ctrl+v", "ctrl+v")
            d.key("ctrl+s")
            d.type("a\n")
            self.assertEqual(d.files()["a"], "one two"*3)
            d.key("ctrl+z", "ctrl+z", "ctrl+s")
            self.assertEqual(d.files()["a"], "one two")
            d.key("ctrl+y", "ctrl+s")
            self.assertEqual(d.files()["a"], "one two"*2)
            d.key("ctrl+a", "ctrl+x", "ctrl+v", "home", "shift+right", "shift+right", "delete", "ctrl+s")
            self.assertEqual(d.files()["a"], ("one two"*2)[2:])

    def test_unsaved_work_is_never_dropped_silently(self):
        with Desk(files=[NOTE]) as d:
            d.key("super+n")
            d.type("draft")
            d.key("alt+f4")
            self.assertIn("Save changes to this note?", d.texts())
            d.key("esc")
            self.assertIn("Notepad  -  untitled *", d.texts())
            # Opening another file asks as well, then continues after saving.
            d.key("super+e")
            d.row("readme.txt", times=2)
            self.assertIn("Save changes to this note?", d.texts())
            d.click("Save")
            d.type("kept\n")
            self.assertEqual(d.files()["kept"], "draft")
            self.assertIn("Notepad  -  readme.txt", d.texts())
            d.type("x")
            d.key("alt+f4")
            d.click("Discard")
            self.assertEqual(d.log[-1], "log close Notepad")
            self.assertEqual(d.files()["readme.txt"], NOTE[1])

    def test_limits_and_name_checks(self):
        with Desk(files=[NOTE]) as d:
            d.key("super+n")
            d.type("x"*236 + "\nyyy")  # a line break takes three bytes
            self.assertTrue(any(t.startswith("240 of 240") for t in d.texts()))
            d.key("ctrl+s")
            for name in ("two words", "a/b", "..", "a:b"):
                d.key("ctrl+a")
                d.type(name + "\n")
                self.assertIn("Save note", d.texts())
            d.key("ctrl+a")
            d.type("readme.txt\n")  # another file already has this name
            self.assertEqual(d.files(), dict([NOTE]))
            d.key("ctrl+a")
            d.type("x"*20 + "\n")  # the field stops at 16 characters
            self.assertEqual(d.files()["x"*16], "x"*236 + BREAK + "y")

    def test_word_selection_and_drag(self):
        with Desk() as d:
            d.key("super+n")
            d.type("alpha beta gamma")
            page = d.find("Line 1, column 17")
            left = page.x - page.w//2
            top = d.find("Notepad  -  untitled *").y + 36 + 48  # below title and toolbar
            d.double((left + 70, top))
            d.type("X")
            d.key("ctrl+s")
            d.type("w\n")
            self.assertEqual(d.files()["w"], "alpha X gamma")
            d.drag((left + 6, top), (left + 400, top))
            d.type("Z")
            d.key("ctrl+s")
            self.assertEqual(d.files()["w"], "Z")

    def test_greek_and_korean_input(self):
        with Desk() as d:
            d.key("super+n")
            for char in "Καλή":
                d.ask(f"event {1 | 0x1e << 8 | int.from_bytes(char.encode(), 'little') << 32}")
            for key in "dkssud":  # the two-set keys for an-nyeong
                d.ask(f"event {1 | 0x20 << 8 | (512 + ord(key)) << 32}")
            d.key("ctrl+s")
            d.type("greeting\n")
            self.assertEqual(d.files()["greeting"], "Καλή안녕")
            d.key("backspace", "ctrl+s")
            self.assertEqual(d.files()["greeting"], "Καλή안")


class Files(unittest.TestCase):
    def test_copy_rename_delete_restore(self):
        with Desk(files=[NOTE, PLAN]) as d:
            d.key("super+e")
            d.row("readme.txt")
            d.click("Copy")
            d.key("ctrl+a")
            d.type("copy.txt\n")
            self.assertEqual(d.files()["copy.txt"], NOTE[1])
            d.click("Rename")
            d.key("ctrl+a")
            d.type("lab\n")  # taken, so the dialog stays
            self.assertIn("Rename file", d.texts())
            d.key("ctrl+a")
            d.type("second.txt\n")
            self.assertEqual(set(d.files()), {"readme.txt", "lab", "second.txt"})
            d.row("readme.txt")
            d.click("Delete")
            d.key("esc")
            self.assertIn("readme.txt", d.files())
            d.click("Delete")
            d.click("Delete")
            self.assertNotIn("readme.txt", d.files())
            d.click("Previous snapshot")
            d.row("readme.txt")
            self.assertIn("Missing from current files", d.texts())
            d.click("Restore")
            self.assertEqual(d.files()["readme.txt"], NOTE[1])
            # A name that exists again can only come back as a copy.
            d.click("Previous snapshot")
            d.row("lab")
            d.click("Restore")
            d.key("enter")
            self.assertEqual(d.files()["lab.old"], PLAN[1])

    def test_keyboard_only(self):
        with Desk(files=[("a", "1"), ("b", "2"), ("c", "3")]) as d:
            d.key("super+e")
            for _ in range(7):  # toolbar, search and tabs come first
                d.key("tab")
            d.key("tab", "down", "down", "delete", "enter")
            self.assertEqual(set(d.files()), {"a", "b"})
            d.key("up", "enter")
            self.assertRegex(" ".join(d.texts()), r"Notepad  -  [ab]")

    def test_search_and_full_volume(self):
        files = [(f"file{i:02}", f"text {i}") for i in range(32)]
        with Desk(files=files) as d:
            d.key("super+e")
            d.click("Search names and text")
            d.type("TEXT 17")
            self.assertEqual(self.rows(d), ["file17"])
            d.key("super+n")
            d.type("no room")
            d.key("ctrl+s")
            d.type("extra\n")
            self.assertNotIn("extra", d.files())
            self.assertIn("Save note", d.texts())

    def rows(self, d):
        """File names in the list, without the details beside it."""
        labels = d.labels()
        side = next(label for label in labels if label.text == "Previous snapshot")
        return [t.text for t in labels if t.text.startswith("file") and t.x < side.x + side.w//2]

    def test_wheel_and_scrollbar(self):
        files = [(f"file{i:02}", "x") for i in range(30)]
        with Desk(files=files) as d:
            d.key("super+e")
            first = d.find("file00", 0)
            for _ in range(20):
                d.pointer(first.x, first.y + 60, wheel=1)
            self.assertNotIn("file00", self.rows(d))
            self.assertIn("file29", self.rows(d))
            for _ in range(20):
                d.pointer(first.x, first.y + 60, wheel=-1)
            self.assertIn("file00", self.rows(d))
            size = next(label for label in d.labels() if label.text == "1 B")
            lane = size.x + size.w//2 + 16  # right of the size column
            d.drag((lane, first.y), (lane, first.y + 300))
            self.assertIn("file29", self.rows(d))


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
            d.row("web", times=2)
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
            d.click("Cloud sea")
            d.click("High contrast")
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
            self.assertNotIn("Current files", d.texts())
            d.click((87, 777))
            self.assertIn("Current files", d.texts())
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

    def test_context_menu_and_console(self):
        with Desk() as d:
            d.click((1000, 700), buttons=2)
            d.click("Full-screen console")
            self.assertEqual(d.log[-1], "exit 1")
            d.click((1000, 700), buttons=2)
            d.key("up", "up", "enter")
            self.assertIn(d.log[-1], ("log open Settings", "log open System Monitor", "log open Terminal"))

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
            codes = [*b"ls -a", 13, 16, 2, 1, 5, 4, 8, 27, 9, 21, 7]
            self.assertEqual(d.ask("keys"), [f"keys {codes}"])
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

    def play(self, seed, width, height, files, steps=900):
        rng = random.Random(seed)
        keys = ["enter", "esc", "tab", "up", "down", "left", "right", "home", "end", "pageup", "pagedown",
                "delete", "backspace", "super", "shift+tab", "alt+tab", "alt+f4", "ctrl+esc", "menu",
                *(f"super+{k}" for k in ("left", "right", "up", "down", "d", "e", "t", "n", "i")),
                *(f"ctrl+{k}" for k in "acvxzysno")]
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
                    d.ask("print line of output\\n")
                if step % 9 == 0:
                    d.labels()

    def test_random_input(self):
        with ThreadPoolExecutor(len(self.CASES)) as pool:
            for case, job in [(case, pool.submit(self.play, *case)) for case in self.CASES]:
                with self.subTest(seed=case[0]):
                    job.result()


if __name__ == "__main__":
    unittest.main()
