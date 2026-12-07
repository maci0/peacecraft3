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
        before = {'/tmp/old.rgp': (1.0, 10)}
        self.assertEqual(profile.new_captures(before, {'/tmp/old.rgp': (1.0, 10)}), set())
        self.assertEqual(profile.new_captures(before, {'/tmp/old.rgp': (2.0, 10)}), {'/tmp/old.rgp'})
        self.assertEqual(profile.new_captures(before, {'/tmp/old.rgp': (1.0, 10), '/tmp/new.rgp': (3.0, 5)}),
                         {'/tmp/new.rgp'})

    def test_zero_byte_capture_is_not_a_capture(self):
        self.assertEqual(profile.new_captures({}, {'/tmp/a.rgp': (1.0, 0)}), set())
        self.assertEqual(profile.new_captures({'/tmp/a.rgp': (1.0, 10)}, {'/tmp/a.rgp': (2.0, 0)}), set())
        self.assertEqual(profile.capture_verdict(0, {}, {'/tmp/a.rgp': (1.0, 0)}), 1)

    def test_disappearing_captures_are_not_new(self):
        self.assertEqual(profile.new_captures({'/tmp/old.rgp': (1.0, 10)}, {}), set())

    def test_snapshot_captures_of_empty_directory_is_empty(self):
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            self.assertEqual(profile.snapshot_captures(tmp), {})
            Path(tmp, 'empty.rgp').touch()
            Path(tmp, 'a.rgp').write_bytes(b'x')
            Path(tmp, 'b.txt').touch()
            snapshot = profile.snapshot_captures(tmp)
            self.assertEqual(snapshot[str(Path(tmp, 'empty.rgp'))][1], 0)
            self.assertEqual(profile.new_captures({}, snapshot), {str(Path(tmp, 'a.rgp'))})


class CaptureVerdictTests(unittest.TestCase):
    def test_clean_exit_without_capture_fails(self):
        self.assertEqual(profile.capture_verdict(0, {}, {}), 1)
        self.assertEqual(profile.capture_verdict(0, {'/tmp/a.rgp': (1.0, 10)}, {'/tmp/a.rgp': (1.0, 10)}), 1)

    def test_clean_exit_with_new_capture_passes(self):
        self.assertEqual(profile.capture_verdict(0, {}, {'/tmp/a.rgp': (1.0, 10)}), 0)
        self.assertEqual(profile.capture_verdict(0, {'/tmp/a.rgp': (1.0, 10)}, {'/tmp/a.rgp': (2.0, 10)}), 0)

    def test_app_failure_stays_failure_even_with_capture(self):
        self.assertEqual(profile.capture_verdict(3, {}, {'/tmp/a.rgp': (1.0, 10)}), 3)

    def test_doctor_source_does_not_probe_vulkaninfo(self):
        source = Path(__file__).with_name('profile.py').read_text()
        self.assertNotIn("probe([tools['vulkaninfo']", source)
        self.assertIn('vulkaninfo_path', source)


if __name__ == '__main__':
    unittest.main()
