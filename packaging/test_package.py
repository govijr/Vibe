"""Packaging regressions that run on every CI host without native build tools."""

from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch

import package


class WindowsPackagingTests(unittest.TestCase):
    def test_windows_installer_uses_valid_multisize_ico(self):
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp)
            binary = output / "test.exe"
            binary.write_bytes(b"test executable")
            artifact = output / "Setup.exe"
            with patch.object(package, "velopack", return_value=("win-x64", [artifact])) as pack:
                self.assertEqual(package.windows(binary, output, "0.2.4", "x64", []), [artifact])
            args = pack.call_args.args
            self.assertEqual(args[0], "Windows")
            icon = args[6]
            self.assertEqual(icon.suffix, ".ico")
            data = icon.read_bytes()
            reserved, kind, count = struct.unpack_from("<HHH", data)
            self.assertEqual((reserved, kind), (0, 1))
            self.assertGreater(count, 1)
            sizes = set()
            for index in range(count):
                width, height, _, _, planes, bits, length, offset = struct.unpack_from("<BBBBHHII", data, 6 + index * 16)
                width, height = width or 256, height or 256
                self.assertEqual((planes, bits), (1, 32))
                self.assertGreaterEqual(offset, 6 + 16 * count)
                self.assertLessEqual(offset + length, len(data))
                image = data[offset:offset + length]
                self.assertEqual(image[:8], b"\x89PNG\r\n\x1a\n")
                self.assertEqual(struct.unpack_from(">II", image, 16), (width, height))
                sizes.add(width)
            self.assertTrue({16, 32, 48, 256}.issubset(sizes))


if __name__ == "__main__":
    unittest.main()
