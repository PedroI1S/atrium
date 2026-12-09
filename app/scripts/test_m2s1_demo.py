"""M2 stage 1 test stubs (contract docs/contracts/m2-stage1.md): M2S1-15 requirements 3-4.

Bodies are M2S1-15's, which removes each skip as it implements the test.
Run: python3 -m unittest discover -s app/scripts -p 'test_*.py'
"""

import unittest


@unittest.skip("M2S1-15")
class M2S1Stubs(unittest.TestCase):
    def test_demo_drives_every_section_8_view(self):
        """Requirement 3: `m2s1_demo.py` drives every §8 view on a temporary repository."""
        raise NotImplementedError("M2S1-15")

    def test_demo_external_worker_worktree(self):
        """Requirement 3, S18: an external worker worktree commits before review; SinceBase shows exactly its files."""
        raise NotImplementedError("M2S1-15")

    def test_demo_passes_on_linux_and_macos(self):
        """Requirement 3."""
        raise NotImplementedError("M2S1-15")

    def test_budget_tests_pass_under_slot_path(self):
        """Requirement 4: the project's budget tests pass with the checkout under a slot path."""
        raise NotImplementedError("M2S1-15")


if __name__ == "__main__":
    unittest.main()
