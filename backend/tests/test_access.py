"""Who gets in without the token: the one rule, and the gateway's door that uses it."""
import os
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from websockets.datastructures import Headers
from websockets.http11 import Request
from websockets.server import ServerProtocol

from access import trusted
from voice_gateway import Gateway

PHONE = "100.97.34.29"  # his phone on the tailnet
OUTSIDE = "203.0.113.9"  # a public address
HERE = "127.0.0.1"


class TrustedTest(unittest.TestCase):
    def test_the_tailnet_is_trusted_and_nothing_else_is(self) -> None:
        for address in ("100.64.0.1", PHONE, "100.111.103.51", "100.127.255.254"):
            self.assertTrue(trusted(address), address)
        for address in ("100.63.255.255", "100.128.0.1", OUTSIDE, "192.168.0.8", "10.0.0.10", "172.19.0.2", HERE,
                        "::1", "fe80::1", "", None, "not an address"):
            self.assertFalse(trusted(address), address)

    def test_the_networks_are_a_setting(self) -> None:
        with mock.patch.dict(os.environ, {"VELODY_TRUSTED_NETS": "192.0.2.0/24, 2001:db8::/32"}):
            self.assertTrue(trusted("192.0.2.9"))
            self.assertTrue(trusted("2001:db8::1"))
            self.assertFalse(trusted(PHONE))
        with mock.patch.dict(os.environ, {"VELODY_TRUSTED_NETS": ""}):
            self.assertFalse(trusted(PHONE))

    def test_a_setting_that_cannot_be_read_is_an_error(self) -> None:
        with mock.patch.dict(os.environ, {"VELODY_TRUSTED_NETS": "nope"}):
            with self.assertRaises(ValueError):
                trusted(PHONE)


class GatewayGateTest(unittest.TestCase):
    def setUp(self) -> None:
        self.gateway = Gateway(None, "secret")

    def answer(self, path: str, address: str):
        """The gateway's answer to one request; None means that a WebSocket may open."""
        connection = SimpleNamespace(remote_address=(address, 50000), respond=ServerProtocol().reject)
        return self.gateway.process_request(connection, Request(path, Headers({"Host": f"{address}:8121"})))

    def test_a_phone_of_the_tailnet_needs_no_token(self) -> None:
        for path in ("/v1/voice", "/v1/voice?token=", "/v1/voice?device=fold"):
            self.assertIsNone(self.answer(path, PHONE), path)

    def test_anyone_else_needs_the_token(self) -> None:
        for address in (OUTSIDE, HERE):
            self.assertEqual(self.answer("/v1/voice", address).status_code, 401, address)
            self.assertEqual(self.answer("/v1/voice?token=wrong", address).status_code, 401, address)
            self.assertIsNone(self.answer("/v1/voice?token=secret", address), address)

    def test_the_operator_line_stays_this_machine_s_and_keeps_its_token(self) -> None:
        for path in ("/v1/operator", "/v1/operator?token=secret"):
            self.assertEqual(self.answer(path, PHONE).status_code, 403, path)
            self.assertEqual(self.answer(path, OUTSIDE).status_code, 403, path)
        self.assertEqual(self.answer("/v1/operator", HERE).status_code, 401)
        self.assertIsNone(self.answer("/v1/operator?token=secret", HERE))

    def test_health_is_open_and_the_rest_is_not_found(self) -> None:
        self.assertEqual(self.answer("/health", OUTSIDE).status_code, 200)
        self.assertEqual(self.answer("/nope", PHONE).status_code, 404)


if __name__ == "__main__":
    unittest.main()
