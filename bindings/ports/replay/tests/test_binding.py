"""A debug build must not pass as the current build of a binding."""
import os
import sys
import tempfile
import unittest
import zipfile

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import binding  # noqa: E402


class DebugBuild(unittest.TestCase):
    def problems(self, content):
        with tempfile.TemporaryDirectory() as root:
            wheels = os.path.join(root, "bindings", "target", "wheels")
            os.makedirs(wheels)
            with zipfile.ZipFile(os.path.join(wheels, "tower_mcp-0-any.whl"), "w") as wheel:
                wheel.writestr("tower_mcp/_native.abi3.so", content)
            return binding.current_build(os.path.join(root, "bindings"))["python"]["problems"]

    def test_debug_wheel_is_a_problem(self):
        found = self.problems(b"code " + binding.DEBUG_MARK + b" code")
        self.assertEqual(len(found), 1)
        self.assertIn("debug build", found[0])

    def test_release_wheel_is_not(self):
        self.assertEqual(self.problems(b"code"), [])


if __name__ == "__main__":
    unittest.main()
