import os
import tempfile
import unittest
from unittest.mock import patch

import fakeudev


class PadNotification(unittest.TestCase):
    def test_only_a_mounted_pad_triggers_a_second_notification(self):
        pad = dict(ACTION="add", SUBSYSTEM="input", ID_INPUT_JOYSTICK="1",
                   DEVNAME="/dev/input/event261")
        with tempfile.TemporaryDirectory() as directory, patch("fakeudev.ctypes.CDLL") as libc:
            path = os.path.join(directory, "event261")
            open(path, "w").close()
            os.utime(path, (1, 1))
            for change in (dict(ACTION="remove"), dict(ID_INPUT_JOYSTICK="0"),
                           dict(DEVNAME="/dev/input/event261/../event1")):
                fakeudev.notify_sdl({**pad, **change})
            libc.assert_not_called()
            fd = os.open(directory, os.O_DIRECTORY)
            libc.return_value.open_tree.return_value = fd
            fakeudev.notify_sdl(pad)
            self.assertGreater(os.stat(path).st_mtime, 1)
            with self.assertRaises(OSError):
                os.fstat(fd)
