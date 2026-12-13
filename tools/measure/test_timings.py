"""Regression checks for the two timing report commands."""
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


class Timings(unittest.TestCase):
    def report(self, script, *contents, options=()):
        with tempfile.TemporaryDirectory() as folder:
            paths = []
            for i, text in enumerate(contents):
                path = Path(folder) / f"run{i}"
                path.write_text(text)
                paths.append(path)
            return subprocess.run(
                [sys.executable, Path(__file__).with_name(script), *options, *paths],
                capture_output=True,
                text=True,
            )

    def test_extended_dumps_keep_the_total_in_column_six(self):
        row = "0.1 2.0 0.2 0.3 0.4 3.25"
        extra = " 0.01 0.04 1.8 0.02 0.13"
        result = self.report("own_frame.py", row, row + extra, row + extra + " 0.00")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.count("median 3.25 ms"), 4)

    def test_cannot_match_a_partial_capture(self):
        row = "0 0 0 0 0 1\n"
        result = self.report("own_frame.py", row, row * 2)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("counts differ", result.stderr)

    def test_wall_intervals_and_percentile_boundary(self):
        clock = "1 4.0\n" * 100
        latency = "draw,clock,interval_ms,gpu_passes_ms\n"
        latency += "1,1,3.9,1.0\n" * 99 + "2,2,4.1,1.0\n"
        result = self.report("frame_floor.py", clock, latency)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("PASS", result.stdout)
        self.assertIn("MISS", result.stdout)
        self.assertIn("p99 4.1000 ms", result.stdout)

    def test_worst_one_percent_averages_intervals_including_the_longest_frame(self):
        # 101 frames includes two in the slow tail. A single 9ms hitch
        # should matter even when the percentile itself meets the floor.
        clock = "0 1\n" * 100 + "1 9\n"
        self.assertEqual(self.report("frame_floor.py", clock).returncode, 0)
        result = self.report("frame_floor.py", clock, options=("--tail-mean",))
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("slowest 1% mean 5.0000 ms (200.00 fps), gate mean", result.stdout)

    def test_reject_incomplete_or_nonfinite_wall_captures(self):
        header = "draw,clock,interval_ms,gpu_passes_ms\n"
        for data in ["", "0 inf", header, header + "1,1,2", header + "1,1,nan,"]:
            self.assertEqual(self.report("frame_floor.py", data).returncode, 2)


if __name__ == "__main__":
    unittest.main()
