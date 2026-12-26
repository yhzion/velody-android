"""Who gets in without the token: the devices he has named, and the gateway's door that asks for them."""
import os
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from websockets.datastructures import Headers
from websockets.http11 import Request
from websockets.server import ServerProtocol

import access
import voice_gateway

PHONE = "100.64.1.2"  # the one he has named (addresses here are invented)
STRANGER = "100.64.7.7"  # another device of his tailnet, or the phone's address of last month
OUTSIDE = "203.0.113.9"
HERE = "127.0.0.1"


class AccessTest(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.file = Path(folder.name) / "trusted-nets"
        for patch in (mock.patch.object(access, "_networks", ()), mock.patch.dict(os.environ)):
            patch.start()
            self.addCleanup(patch.stop)
        os.environ.pop("VELODY_TRUSTED_NETS", None)

    def named(self, text: str, mode: int = 0o600) -> None:
        self.file.write_text(text)
        self.file.chmod(mode)
        access.load(self.file)


class TrustedTest(AccessTest):
    def test_nobody_is_trusted_until_he_names_somebody(self) -> None:
        access.load(self.file)
        for address in (PHONE, STRANGER, OUTSIDE, HERE, "::1", "", None):
            self.assertFalse(access.trusted(address), address)

    def test_an_address_is_one_device_and_a_network_all_of_its_own(self) -> None:
        self.named(f"# my phone\n\n  {PHONE}  # since December\n192.0.2.0/24\n2001:db8::/32\n")
        for address in (PHONE, f"::ffff:{PHONE}", "192.0.2.9", "2001:db8::1"):
            self.assertTrue(access.trusted(address), address)
        for address in ("100.64.1.1", "100.64.1.3", STRANGER, OUTSIDE, HERE, "::1", "", None, "not an address"):
            self.assertFalse(access.trusted(address), address)

    def test_the_variable_goes_before_the_file(self) -> None:
        with mock.patch.dict(os.environ, {"VELODY_TRUSTED_NETS": f"192.0.2.0/24, {STRANGER}"}):
            self.named(PHONE)
            self.assertEqual([access.trusted(a) for a in ("192.0.2.9", STRANGER, PHONE)], [True, True, False])
        with mock.patch.dict(os.environ, {"VELODY_TRUSTED_NETS": ""}):
            self.named(PHONE)
            self.assertFalse(access.trusted(PHONE))

    def test_what_cannot_be_read_is_an_error_and_lets_nobody_in(self) -> None:
        for wrong in ("nope", "100.64.1.2/10", "100.64.1", "100.64.1.2 100.64.7.7"):
            with self.subTest(wrong), self.assertRaises(ValueError):
                self.named(f"{PHONE}\n{wrong}\n")
            self.assertFalse(access.trusted(PHONE))

    def test_a_file_that_others_can_write_is_refused(self) -> None:
        for mode in (0o620, 0o602, 0o664):
            with self.subTest(oct(mode)), self.assertRaises(PermissionError):
                self.named(PHONE, mode)
            self.assertFalse(access.trusted(PHONE))
        self.named(PHONE, 0o644)
        self.assertTrue(access.trusted(PHONE))

    def test_this_machine_is_in_no_network(self) -> None:
        self.named("0.0.0.0/0\n::/0\n127.0.0.1\n")
        self.assertTrue(access.trusted(OUTSIDE))
        for address in (HERE, "127.0.0.2", "::1", "::ffff:127.0.0.1"):
            self.assertFalse(access.trusted(address), address)


class GatewayGateTest(AccessTest):
    def setUp(self) -> None:
        super().setUp()
        self.gateway = voice_gateway.Gateway(None, "secret")
        self.named(PHONE)

    def answer(self, path: str, address: str, **headers: str):
        """The gateway's answer to one request; None means that a WebSocket may open."""
        connection = SimpleNamespace(remote_address=(address, 50000), respond=ServerProtocol().reject)
        return self.gateway.process_request(connection, Request(path, Headers({"Host": "100.64.0.1:8121"} | headers)))

    def test_his_phone_needs_no_token(self) -> None:
        for path in ("/v1/voice", "/v1/voice?token=", "/v1/voice?device=fold"):
            self.assertIsNone(self.answer(path, PHONE), path)

    def test_anyone_else_needs_the_token(self) -> None:
        for address in (STRANGER, OUTSIDE, HERE):
            self.assertEqual(self.answer("/v1/voice", address).status_code, 401, address)
            self.assertEqual(self.answer("/v1/voice?token=wrong", address).status_code, 401, address)
            self.assertIsNone(self.answer("/v1/voice?token=secret", address), address)

    def test_a_page_on_his_phone_needs_the_token(self) -> None:
        for origin in ("https://evil.example", "null", "", "http://100.64.0.1:8121"):
            self.assertEqual(self.answer("/v1/voice", PHONE, Origin=origin).status_code, 401, origin)
        self.assertEqual(self.answer("/v1/voice", PHONE, Host="evil.example:8121", Origin="http://evil.example:8121").status_code, 401)
        self.assertIsNone(self.answer("/v1/voice?token=secret", PHONE, Origin="https://evil.example"))

    def test_the_operator_line_stays_this_machine_s_and_keeps_its_token(self) -> None:
        self.named("0.0.0.0/0\n::/0\n")
        for path in ("/v1/operator", "/v1/operator?token=secret"):
            self.assertEqual(self.answer(path, PHONE).status_code, 403, path)
            self.assertEqual(self.answer(path, OUTSIDE).status_code, 403, path)
        for here in (HERE, "::1"):
            self.assertEqual(self.answer("/v1/operator", here).status_code, 401)
            self.assertEqual(self.answer("/v1/voice", here).status_code, 401)
            self.assertIsNone(self.answer("/v1/operator?token=secret", here))

    def test_health_is_open_and_the_rest_is_not_found(self) -> None:
        self.assertEqual(self.answer("/health", OUTSIDE).status_code, 200)
        self.assertEqual(self.answer("/nope", PHONE).status_code, 404)

    def test_the_gateway_does_not_start_on_a_setting_it_cannot_read(self) -> None:
        with (mock.patch.dict(os.environ, {"VELODY_TRUSTED_NETS": "nope"}), mock.patch.object(voice_gateway, "make_deps"),
              mock.patch.object(voice_gateway, "load_token", return_value="secret"),
              mock.patch.object(voice_gateway.Gateway, "serve", new_callable=mock.AsyncMock) as serve):
            with self.assertRaises(ValueError):
                voice_gateway.main()
            serve.assert_not_called()


if __name__ == "__main__":
    unittest.main()
