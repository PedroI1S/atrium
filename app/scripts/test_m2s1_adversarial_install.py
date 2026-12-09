"""M2 stage 1 test stubs (contract docs/contracts/m2-stage1.md): Hostile S17 (13b's script path, contract §2).

Bodies are M2S1-13b's, which removes each skip as it implements the test.
Run: python3 -m unittest discover -s app/scripts -p 'test_*.py'
"""

import unittest


@unittest.skip("M2S1-13b")
class M2S1Stubs(unittest.TestCase):
    def test_hostile_s17_symlinked_or_writable_stable_root(self):
        """A symlinked, group-writable or foreign-owned stable root or commit folder."""
        raise NotImplementedError("M2S1-13b")

    def test_hostile_s17_ref_shaped_arguments(self):
        """Option-shaped and non-commit refs."""
        raise NotImplementedError("M2S1-13b")

    def test_hostile_s17_pruning_with_a_lying_lock_file(self):
        """A lock file naming another process or a missing folder."""
        raise NotImplementedError("M2S1-13b")


if __name__ == "__main__":
    unittest.main()
