"""Tests of the pure parts of startup_bench.py: python3 -m unittest test_startup_bench (from app/scripts)"""

import unittest

import startup_bench


class WindowOverranTest(unittest.TestCase):
    # The pop-out was asked for at 1_000_000 ms (`at` 1_000_450 minus `readyMs` 450).
    OPENED = {"at": 1_000_450, "readyMs": 450}

    def test_window_that_ended_before_the_request_is_clean(self):
        self.assertIsNone(startup_bench.window_overran(999_000, self.OPENED))

    def test_window_that_ended_exactly_at_the_request_is_clean(self):
        self.assertIsNone(startup_bench.window_overran(1_000_000, self.OPENED))

    def test_window_that_ran_past_the_request_is_flagged_with_the_overrun(self):
        reason = startup_bench.window_overran(1_010_000, self.OPENED)
        self.assertIsNotNone(reason)
        self.assertIn("10.0 s", reason)


if __name__ == "__main__":
    unittest.main()
