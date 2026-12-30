#!/usr/bin/env python3
"""The kinds of build that build.py makes, without running Cargo: what each is built with, and what its file is called.

  python tools/test_build.py
"""
import sys
import unittest
from unittest.mock import patch

import build


class Kinds(unittest.TestCase):
    def commands(self, *args):
        with patch.object(sys, "argv", ["build.py", *args]), patch.object(build, "run") as run, \
                patch.object(build.os, "utime"), patch.object(build.os, "environ", build.os.environ.copy()), \
                patch.object(build.pathlib.Path, "exists", return_value=False), patch.object(build.pathlib.Path, "mkdir"), \
                patch.object(sys, "dont_write_bytecode"):
            build.main()
        return [[str(a) for a in call.args] for call in run.call_args_list]

    def test_what_each_is_built_with(self):
        for args, features, kind in (([], [], "receive-only"), (["--transmit"], ["--features", "transmit"], "transmit"),
                                     (["--diag"], ["--features", "diag"], "receive-only-diag"),
                                     (["--transmit", "--diag"], ["--features", "transmit,diag"], "transmit-diag"),
                                     (["--bench"], ["--features", "tx-bench"], "bench")):
            for quick in ([], ["--quick"]):
                with self.subTest(args=args + quick):
                    cmds = self.commands(*args, *quick)
                    rust = next(c for c in cmds if c[:2] == ["cargo", "rustc"])
                    self.assertEqual(rust[rust.index("-Zbuild-std-features=optimize_for_size") + 1:rust.index("--")], features)
                    self.assertTrue(rust[-1].endswith(f"link-{kind}.tar"))
                    slot = next(c for c in cmds if "tools/rt880_slot.py" in c)
                    self.assertTrue(slot[3].endswith(f"-{kind}-slot.bin"), slot)
                    self.assertEqual(any(c[:2] == ["cargo", "test"] for c in cmds), not quick)
                    self.assertFalse(any("tools/rt880_flash.py" in c for c in cmds), "nothing is installed")

    def test_what_isnt_a_kind_stops(self):
        for args in (["--bench", "--transmit"], ["--bench", "--diag"], ["--transmti"], ["NAME"]):
            with patch("sys.stderr"), self.assertRaises(SystemExit):
                self.commands(*args)


if __name__ == "__main__":
    unittest.main()
