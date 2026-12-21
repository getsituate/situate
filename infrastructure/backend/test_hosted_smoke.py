import re
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import hosted_smoke as smoke
from host import runtime


class HostedSmokeTest(unittest.TestCase):
    def setUp(self):
        directory = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.stack = smoke.Stack(directory, "sha256:" + "a" * 64)
        self.run = self.enterContext(patch.object(smoke.subprocess, "run"))

    def test_sign_in_code_accepts_plain_and_explanatory_messages(self):
        for text in ("012345", "Sign in\r\n\r\n012345\r\nValid for 10 minutes\r\n"):
            self.assertEqual(smoke.sign_in_code(text), "012345")

    def test_sign_in_code_rejects_missing_or_ambiguous_codes(self):
        for text in ("", "1234567", "123456\n654321"):
            with self.assertRaisesRegex(RuntimeError, "one six-digit code"):
                smoke.sign_in_code(text)

    def test_refuses_unknown_commands_and_malformed_operands_before_launch(self):
        digest = self.stack.image
        for action, value in (("run", digest), ("image", "--help"), ("image", digest + "\n"),
                              ("gateway", "--format@" + digest), ("postgres", "caddy@" + digest),
                              ("mailpit", "axllent/mailpit:v1.30.0"), ("container", "--help"),
                              ("container", "b" * 64 + "\n" + "c" * 64), ("inbox", "message/../messages")):
            with self.subTest(action=action, value=value), self.assertRaises(RuntimeError):
                self.stack.docker(action, value)
        self.run.assert_not_called()

    def test_inspection_passes_pinned_images_and_ids_as_single_operands(self):
        compose = (smoke.HOST / "compose.yaml").read_text()
        pg, gateway = re.findall(r"^    image: (.+@sha256:.+)$", compose, re.M)
        mail = smoke.mailpit(self.stack.directory)["image"]
        for action, value in (("image", self.stack.image), ("gateway", gateway), ("postgres", pg),
                              ("mailpit", mail), ("container", "b" * 64)):
            with self.subTest(action=action):
                self.stack.docker(action, value)
                command = self.run.call_args.args[0]
                self.assertEqual(command[:3], ["docker", "--host", "unix:///var/run/docker.sock"])
                self.assertEqual(command[-2:], ["--", value])

    def test_invalid_postgres_id_never_reaches_database_probe(self):
        with patch.object(self.stack, "ready"), patch.object(smoke, "database_info") as probe:
            self.run.side_effect = [Mock(stdout=value) for value in (
                "", "", "b" * 64, self.stack.image, "127.0.0.1:1234", "--help")]
            with self.assertRaisesRegex(RuntimeError, "PostgreSQL container ID"):
                self.stack.start(initialize=True)
            probe.assert_not_called()

    def test_ingress_pins_match_compose_and_caddy(self):
        compose = (smoke.HOST / "compose.yaml").read_text()
        self.assertIn(f"- subnet: {runtime.INGRESS}\n", compose)
        for service, address in (("gateway", runtime.GATEWAY_IP), ("backend", runtime.BACKEND_IP)):
            block = re.split(r"\n  \S", compose.split(f"\n  {service}:\n")[1], maxsplit=1)[0]
            self.assertIn(f"      ingress:\n        ipv4_address: {address}\n", block)
        self.assertIn(f"reverse_proxy {runtime.BACKEND_IP}:8080 {{", (smoke.HOST / "Caddyfile").read_text())
