"""M2 stage 1 test stubs (contract docs/contracts/m2-stage1.md): S17: `scripts/install-stable` (M2S1-15).

Bodies are M2S1-15's, which removes each skip as it implements the test.
Run: python3 -m unittest discover -s app/scripts -p 'test_*.py'
"""

import unittest


@unittest.skip("M2S1-15")
class M2S1Stubs(unittest.TestCase):
    def test_idempotent_install(self):
        """S17: installing the same ref twice changes nothing."""
        raise NotImplementedError("M2S1-15")

    def test_two_retained_versions(self):
        """S17."""
        raise NotImplementedError("M2S1-15")

    def test_upgrade_prunes_to_three_keeping_the_running_one(self):
        """S17: never deletes the folder of a running daemon (lock file)."""
        raise NotImplementedError("M2S1-15")

    def test_modes_and_owner(self):
        """S17: binaries and folders 0755, owned by the user."""
        raise NotImplementedError("M2S1-15")

    def test_unrelated_folder_in_stable_root_is_ignored_by_s16(self):
        """S17, S16."""
        raise NotImplementedError("M2S1-15")

    def test_development_run_changes_nothing_under_stable_home(self):
        """S17: socket, lock, identity, database and slots stay apart."""
        raise NotImplementedError("M2S1-15")

    def test_refuses_on_macos_until_m2s1_18(self):
        """S16, S17 (D-245): removed with M2S1-18."""
        raise NotImplementedError("M2S1-15")


if __name__ == "__main__":
    unittest.main()
