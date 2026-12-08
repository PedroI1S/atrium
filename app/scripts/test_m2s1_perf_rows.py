"""M2 stage 1 test stubs (contract docs/contracts/m2-stage1.md): One committed command per §5 performance row (M2S1-14).

Bodies are M2S1-14's, which removes each skip as it implements the test.
Run: python3 -m unittest discover -s app/scripts -p 'test_*.py'
"""

import unittest


@unittest.skip("M2S1-14")
class M2S1Stubs(unittest.TestCase):
    def test_m1_rows_rerun_with_workspace_load(self):
        """M1's §14 rows re-run with 5 workspaces, 50 worktrees, 200 threads (and 4 attached terminals for reconnect)."""
        raise NotImplementedError("M2S1-14")

    def test_terminal_echo(self):
        """Terminal echo: p95 < 30 ms; < 50 ms while a second terminal runs `yes`."""
        raise NotImplementedError("M2S1-14")

    def test_terminal_throughput(self):
        """Terminal throughput: < 10 s each, no `Lagged`, <= 5 % frames over 33 ms."""
        raise NotImplementedError("M2S1-14")

    def test_diff(self):
        """Diff: list painted < 250 ms; first hunk < 150 ms."""
        raise NotImplementedError("M2S1-14")

    def test_diff_scrolling(self):
        """Diff scrolling: <= 1 % frames over 16.7 ms."""
        raise NotImplementedError("M2S1-14")

    def test_status(self):
        """Status: p95 < 200 ms."""
        raise NotImplementedError("M2S1-14")

    def test_worktree_creation(self):
        """Worktree creation: p95 < 2 s."""
        raise NotImplementedError("M2S1-14")

    def test_runner_overhead(self):
        """Runner overhead: p95 < 200 ms."""
        raise NotImplementedError("M2S1-14")

    def test_check_output(self):
        """Check output: < 15 s, the 10-thread streaming rule holds in a second window, no `Lagged`."""
        raise NotImplementedError("M2S1-14")

    def test_ui_long_tasks_reported(self):
        """The benches report every UI-thread task over 50 ms (§8, 10-12 requirement 4)."""
        raise NotImplementedError("M2S1-14")


if __name__ == "__main__":
    unittest.main()
