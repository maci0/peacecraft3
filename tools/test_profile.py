"""Contract tests for the RADV capture trigger in profile.py.

The trigger touches a file the driver polls; success must mean a capture file
actually appeared, not merely that the touch happened. No GPU or driver runs
here: the detection logic is exercised on synthetic snapshots.

    python3 -m unittest discover -s tools -p 'test_profile.py'
"""

import importlib.util
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location('profile', HERE / 'profile.py')
profile = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(profile)


class CaptureDetectionTests(unittest.TestCase):
    def test_new_and_rewritten_captures_are_detected(self):
        before = {'/tmp/old.rgp': 1.0}
        self.assertEqual(profile.new_captures(before, {'/tmp/old.rgp': 1.0}), set())
        self.assertEqual(profile.new_captures(before, {'/tmp/old.rgp': 2.0}), {'/tmp/old.rgp'})
        self.assertEqual(profile.new_captures(before, {'/tmp/old.rgp': 1.0, '/tmp/new.rgp': 3.0}),
                         {'/tmp/new.rgp'})

    def test_disappearing_captures_are_not_new(self):
        self.assertEqual(profile.new_captures({'/tmp/old.rgp': 1.0}, {}), set())

    def test_snapshot_captures_of_empty_directory_is_empty(self):
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            self.assertEqual(profile.snapshot_captures(tmp), {})
            Path(tmp, 'a.rgp').touch()
            Path(tmp, 'b.txt').touch()
            self.assertEqual(set(profile.snapshot_captures(tmp)), {str(Path(tmp, 'a.rgp'))})


if __name__ == '__main__':
    unittest.main()
