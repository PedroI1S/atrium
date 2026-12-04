"""Tests of the pure verdict in stream_bench.py: python3 -m unittest test_stream_bench (from app/scripts)"""

import unittest

import stream_bench


def report(**changes) -> dict:
    base = {
        "hidden": False,
        "hiddenDuring": 0,
        "frames": 1800,
        "longFrames": 0,
        "longFramesPct": 0.0,
        "frameMs": {"p50": 17, "p95": 17, "p99": 20, "max": 40},
    }
    return base | changes


class VerdictTest(unittest.TestCase):
    def test_no_frames_with_null_p99_is_invalid_and_does_not_raise(self):
        v = stream_bench.verdict(report(frames=0, frameMs={"p50": None, "p95": None, "p99": None, "max": None}))
        self.assertEqual(v["status"], "INVALID")
        self.assertIn("no animation frames", v["reason"])

    def test_hidden_is_invalid(self):
        self.assertEqual(stream_bench.verdict(report(hidden=True))["status"], "INVALID")

    def test_hidden_during_is_invalid(self):
        v = stream_bench.verdict(report(hiddenDuring=3))
        self.assertEqual(v["status"], "INVALID")
        self.assertIn("hidden during", v["reason"])

    def test_missing_statistics_are_invalid(self):
        self.assertEqual(stream_bench.verdict(report(frameMs={"p99": None}))["status"], "INVALID")

    def test_valid_run_within(self):
        v = stream_bench.verdict(report(longFrames=10))
        self.assertEqual(v["status"], "within")
        self.assertAlmostEqual(v["latePct"], 100 * 10 / 1800)

    def test_exactly_one_percent_is_within(self):
        self.assertEqual(stream_bench.verdict(report(frames=1000, longFrames=10))["status"], "within")

    def test_18_of_1795_is_over_even_though_the_rounded_share_reads_1_0(self):
        # 1.003 %: the app's rounded longFramesPct is 1.0, which would pass.
        v = stream_bench.verdict(report(frames=1795, longFrames=18, longFramesPct=1.0))
        self.assertEqual(v["status"], "OVER")
        self.assertGreater(v["latePct"], 1.0)

    def test_p99_over_33_is_over(self):
        self.assertEqual(stream_bench.verdict(report(frameMs={"p99": 34}))["status"], "OVER")

    def test_p99_33_is_within(self):
        self.assertEqual(stream_bench.verdict(report(frameMs={"p99": 33}))["status"], "within")


if __name__ == "__main__":
    unittest.main()
