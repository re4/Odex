"""Exercise the adapter with fake OS objects. No input is sent to the machine."""
import importlib.util
import os
from pathlib import Path
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import sys

spec = importlib.util.spec_from_file_location("desktop", Path(__file__).parents[1] / "src" / "desktop.py")
desktop = importlib.util.module_from_spec(spec)
spec.loader.exec_module(desktop)


class AdapterTests(unittest.TestCase):
    def test_window_identity_and_nonzero_origin(self):
        native = SimpleNamespace(getAppName=lambda: "Writer", getPID=lambda: 30,
                                 title="Example", getHandle=lambda: 123, isActive=True,
                                 isMinimized=False, box=(-12, 8, 640, 480))
        first = desktop.info(native)
        self.assertEqual(first["bounds"], {"x": -12, "y": 8, "width": 640, "height": 480})
        self.assertFalse(first["allowed"])
        self.assertEqual(first["handle"], desktop.info(native)["handle"])
        native.getPID = lambda: 31
        self.assertNotEqual(first["handle"], desktop.info(native)["handle"])

    def test_wayland_declines_before_importing_desktop_packages(self):
        with patch.object(sys, "platform", "linux"), patch.object(desktop, "MAC", False), \
                patch.dict(os.environ, {"DISPLAY": ":0", "XDG_SESSION_TYPE": "wayland"}):
            with self.assertRaisesRegex(RuntimeError, "X11"):
                desktop.run("check", None)

    def test_mac_secure_fields_are_redacted_and_reject_input(self):
        attributes = {"Role": "AXTextField", "Subrole": "AXSecureTextField",
                      "Title": "Private", "Value": "Must not appear", "Enabled": True}
        with patch.dict(sys.modules, {"ApplicationServices": SimpleNamespace()}), \
                patch.object(desktop, "MAC", True), \
                patch.object(desktop, "attr", lambda _, key: attributes.get(key)):
            node = desktop.describe(None, 1, [0], {"handle": "12"})
            self.assertEqual(node["name"], "")
            self.assertIsNone(node["value"])
            with self.assertRaisesRegex(RuntimeError, "password"):
                desktop.perform(None, node, {"SetValue": "Something"})

    def test_linux_secure_field_after_tab_blocks_remainder(self):
        w = {"handle": "10"}
        normal = {"focused": True, "depth": 1, "isPassword": False}
        secure = dict(normal, isPassword=True)
        typed = []
        keyboard = SimpleNamespace(write=lambda text, **kw: typed.append(text), press=typed.append)
        with patch.dict(sys.modules, {"pyautogui": keyboard}), patch.object(desktop, "MAC", False), \
                patch.object(desktop, "foreground", return_value=w), \
                patch.object(desktop, "walk", side_effect=[[(None, normal)], [(None, normal)], [(None, secure)]]):
            with self.assertRaisesRegex(RuntimeError, "password"):
                desktop.keyboard("type", "hello\tblocked")
        self.assertEqual(typed, ["hello", "tab"])

    def test_focus_change_and_security_prompts_are_blocked(self):
        with patch.object(desktop, "foreground", return_value={"handle": "11"}):
            with self.assertRaisesRegex(RuntimeError, "Focus changed"):
                desktop.verify_input({"handle": "10"})
        for app in ["SecurityAgent", "polkit-gnome-authentication-agent"]:
            with self.assertRaisesRegex(RuntimeError, "security prompt"):
                desktop.check_prompt({"app": app})


if __name__ == "__main__":
    unittest.main()
