from ipaddress import IPv4Network
import json
import re
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, call, patch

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

    def test_edge_marks_only_the_local_admin_site_as_test(self):
        sync = "https://sync.getsituate.com {\n}\n"
        admin = "https://admin.getsituate.com {\n}\n"
        for portal in (False, True):
            with self.subTest(portal=portal):
                routes = sync + admin if portal else sync
                edge = smoke.public_edge(self.stack.directory, "caddy", routes, portal)
                self.assertEqual(edge["ports"], ["127.0.0.1::9443"])
                sites = (self.stack.directory / "edge.caddy").read_text()
                self.assertIn("https://sync.getsituate.com:9443 {\n tls internal\n}", sites)
                if portal:
                    self.assertIn("https://admin.getsituate.com:9443 {\n tls internal\n"
                                  " header X-Situate-Environment test\n}", sites)
                else:
                    self.assertNotIn(smoke.ADMIN, sites)
                    self.assertNotIn("X-Situate-Environment", sites)

    def test_checked_out_edge_serves_only_the_reviewed_sites_over_local_tls(self):
        routes = (smoke.HOST / "sync.caddy").read_text()
        smoke.public_edge(self.stack.directory, "caddy", routes, self.stack.portal)
        sites = (self.stack.directory / "edge.caddy").read_text()
        hosts = [smoke.SYNC, smoke.ADMIN] if runtime.ingress_scope() == runtime.ADMIN_SCOPE else [smoke.SYNC]
        self.assertEqual(re.findall(r"^https://([^:]+):9443 \{\n tls internal$", sites, re.M), hosts)
        for host in hosts:
            self.assertNotIn(f"https://{host} {{", sites)

    def test_sync_only_requires_server_rejection_of_admin_tls(self):
        (self.stack.directory / "gate").mkdir()
        replies = {"socket-mode": "0:600", "edge-port": "127.0.0.1:1234", "edge-ca": "test"}
        with patch.object(self.stack, "portal", False), patch.object(self.stack, "docker", replies.__getitem__), \
                patch.object(smoke.ssl, "SSLContext"), patch.object(self.stack, "request") as request, \
                patch.object(self.stack, "connection") as connect:
            with self.assertRaisesRegex(RuntimeError, "Unexpected admin TLS site"):
                self.stack.admit()
            connect.assert_called_once_with(host=smoke.ADMIN)
            self.assertIn(call("/api/session", "{}", unittest.mock.ANY, 404), request.call_args_list)

            for failure in (smoke.ssl.SSLCertVerificationError("wrong host"), smoke.ssl.SSLEOFError()):
                with self.subTest(failure=failure):
                    connect.return_value.connect.side_effect = failure
                    with self.assertRaises(type(failure)):
                        self.stack.admit()
            rejection = smoke.ssl.SSLError()
            rejection.reason = "TLSV1_ALERT_INTERNAL_ERROR"
            connect.return_value.connect.side_effect = rejection
            self.stack.admit()

    def test_unknown_ingress_rejected_before_launch(self):
        with patch.object(runtime, "ingress_scope", return_value="sha256:" + "0" * 64), \
                self.assertRaisesRegex(RuntimeError, "Unreviewed hosted ingress"):
            smoke.Stack(self.stack.directory, self.stack.image)
        self.run.assert_not_called()

    def test_sync_only_refuses_browser_and_admin_configuration_before_launch(self):
        with patch.object(runtime, "ingress_scope", return_value=runtime.SYNC_SCOPE), \
                patch("sys.argv", ["smoke", self.stack.image, "--browser"]), patch.object(smoke.signal, "signal"), \
                patch("sys.stderr") as stderr:
            with self.assertRaises(SystemExit) as error:
                smoke.main()
            self.assertEqual(error.exception.code, 2)
            self.assertIn("--browser requires the reviewed admin portal routes", str(stderr.write.call_args))
            stack = smoke.Stack(self.stack.directory, self.stack.image)
            with self.assertRaisesRegex(RuntimeError, "Admin settings"):
                stack.start(initialize=False, admin_email=smoke.ADMIN_EMAIL)
        self.run.assert_not_called()

    def test_sync_only_submits_report_and_checks_session_across_both_replacements(self):
        candidate = self.stack.image
        previous = "sha256:" + "b" * 64
        stack = Mock(portal=False, store={"postgres_version_num": 170000, "schema": 1, "catalog_fingerprint": "test"})
        with patch.object(smoke, "Stack", return_value=stack) as create, patch.object(smoke.signal, "signal"), \
                patch("sys.argv", ["smoke", candidate, "--previous", previous]), patch("builtins.print"):
            smoke.main()
        self.assertEqual(create.call_args.args[1], previous)
        identity = call.identity(stack.start.return_value, stack.sign_in.return_value)
        events = call.events(stack.sign_in.return_value)
        self.assertEqual(stack.method_calls, [call.configure(), call.start(initialize=True), call.sign_in(),
                                              call.source_budget(), identity, call.replace(candidate),
                                              call.diagnostic_report(), identity, events, call.replace(previous),
                                              identity, events, call.docker("down")])

    def test_public_tls_uses_the_site_name_without_resolving_it(self):
        self.stack.public = True
        self.stack.port = 12345
        self.stack.context = Mock()
        with patch.object(smoke.socket, "create_connection") as dial:
            for host in (smoke.SYNC, smoke.ADMIN):
                connection = self.stack.connection(host=host)
                connection.connect()
                dial.assert_called_with(("127.0.0.1", 12345), 10)
                self.stack.context.wrap_socket.assert_called_with(dial.return_value.__enter__.return_value,
                                                                  server_hostname=host)
                self.assertEqual((connection.host, connection.port), (host, 443))

    def test_only_candidate_reads_admin_email_and_rollback_preserves_other_settings(self):
        hosted = self.stack.directory / "hosted.json"
        original = {"allowed_emails": "all", "smtp": {"sender": smoke.SENDER}}
        hosted.write_text(json.dumps(original))
        hosted.chmod(0o444)
        observed = []

        def docker(action, value=None):
            if action in ("stop", "start"):
                observed.append((action, json.loads(hosted.read_text())))
            return {"container": self.stack.image, "port": "127.0.0.1:1234", "postgres-id": "b" * 64}.get(action)

        with patch.object(self.stack, "portal", True), patch.object(self.stack, "docker", docker), \
                patch.object(self.stack, "ready"), \
                patch.object(smoke, "database_info", return_value={"namespace": "test"}):
            self.stack.start(initialize=True)
            self.stack.start(initialize=False, admin_email=smoke.ADMIN_EMAIL)
            self.stack.start(initialize=False)
        enabled = {**original, "admin_email": smoke.ADMIN_EMAIL}
        self.assertEqual(observed, [("start", original), ("stop", original), ("start", enabled),
                                    ("stop", enabled), ("start", original)])
        self.assertEqual(hosted.stat().st_mode & 0o777, 0o444)

    def test_rollback_disables_tokens_before_the_previous_image_and_checks_reactivation(self):
        candidate = self.stack.image
        previous = "sha256:" + "b" * 64
        stack = Mock(portal=True, store={"postgres_version_num": 170000, "schema": 1, "catalog_fingerprint": "test"})

        def replace(image, admin_email=None):
            stack.image = image
            stack.admin_email = admin_email

        def browser(running, address):
            self.assertEqual(running.image, candidate)
            self.assertEqual(address, "browser@example.test")
            running.admin_portal.assert_called_once()

        check = Mock(side_effect=browser)
        stack.replace.side_effect = replace
        with patch.object(smoke, "Stack", return_value=stack), patch.object(smoke.signal, "signal"), \
                patch("sys.argv", ["smoke", "--browser", candidate, "--previous", previous]), \
                patch.object(smoke, "check_browser", check), patch("builtins.print"):
            smoke.main()
        check.assert_called_once_with(stack, "browser@example.test")
        self.assertEqual(stack.replace.call_args_list, [call(candidate), call(candidate, smoke.ADMIN_EMAIL),
                                                        call(candidate), call(previous), call(candidate, smoke.ADMIN_EMAIL),
                                                        call(candidate, "browser@example.test")])
        stack.request.assert_called_once_with("/api/reports", "{}", stack.admin_portal.return_value, 401,
                                              host=smoke.ADMIN)
        stack.docker.assert_called_once_with("down")

    def test_browser_uses_the_verified_admin_certificate_and_private_pipes(self):
        self.stack.port = 12345
        recipient = "browser@example.test"
        with patch.object(self.stack, "connection") as connect, patch.object(self.stack, "mail_code") as mail, \
                patch.object(smoke.subprocess, "Popen") as launch, patch.object(smoke.select, "select") as wait:
            connect.return_value.sock.getpeercert.return_value = b"leaf"
            mail.return_value = "012345"
            browser = launch.return_value.__enter__.return_value
            browser.stdout.readline.return_value = "code\n"
            wait.return_value = ([browser.stdout], [], [])
            browser.communicate.return_value = ("passed\n", None)
            browser.returncode = 0
            smoke.check_browser(self.stack, recipient)
        connect.assert_called_once_with(host=smoke.ADMIN)
        connect.return_value.sock.getpeercert.assert_called_once_with(binary_form=True)
        self.assertEqual(json.loads(browser.stdin.write.call_args.args[0]),
                         {"port": 12345, "certificate": "bGVhZg==", "admin": recipient, "owner": smoke.EMAIL})
        mail.assert_called_once_with(recipient)
        browser.communicate.assert_called_once_with("012345\n", timeout=90)
        for value in (recipient, smoke.EMAIL, "012345"):
            self.assertNotIn(value, str(launch.call_args))

    def test_browser_failure_does_not_echo_output_or_request_a_code_before_login(self):
        self.stack.port = 12345
        with patch.object(self.stack, "connection") as connect, patch.object(self.stack, "mail_code") as mail, \
                patch.object(smoke.subprocess, "Popen") as launch, patch.object(smoke.select, "select") as wait:
            connect.return_value.sock.getpeercert.return_value = b"leaf"
            browser = launch.return_value.__enter__.return_value
            browser.stdout.readline.return_value = "unexpected output\n"
            wait.return_value = ([browser.stdout], [], [])
            with self.assertRaisesRegex(RuntimeError, "before code entry") as error:
                smoke.check_browser(self.stack, smoke.ADMIN_EMAIL)
            self.assertNotIn("unexpected output", str(error.exception))
            mail.assert_not_called()

    def test_mail_code_selects_the_admin_recipient_not_the_sync_message(self):
        messages = [{"ID": name, "To": [{"Address": address}], "From": {"Address": smoke.SENDER}}
                    for name, address in (("owner", smoke.EMAIL), ("staff", smoke.ADMIN_EMAIL))]
        inbox = {"messages": {"messages": messages}, "message/staff": {"Text": "123456"}}
        with patch.object(self.stack, "inbox", inbox.__getitem__):
            self.assertEqual(self.stack.mail_code(smoke.ADMIN_EMAIL), "123456")

    def test_overlap_proxy_uses_the_candidate_address_on_the_ingress_network(self):
        network = IPv4Network("192.0.2.0/29")
        backend = {"environment": {}, "networks": {"ingress": {"ipv4_address": str(network[3])}}}
        self.stack.file.write_text(json.dumps({"services": {"backend": backend, "gateway": {"ports": []}}}))
        with patch.object(runtime, "INGRESS", network):
            self.stack.configure_overlap("sha256:" + "b" * 64)
        services = json.loads(self.stack.file.read_text())["services"]
        self.assertEqual(services["backend"]["networks"], backend["networks"])
        address = services["candidate"]["networks"]["ingress"]["ipv4_address"]
        self.assertEqual(address, str(network[4]))
        self.assertIn(f"reverse_proxy {address}:8080 {{", (self.stack.directory / "Caddyfile").read_text())

    def test_ingress_pins_match_compose_and_caddy(self):
        compose = (smoke.HOST / "compose.yaml").read_text()
        self.assertIn(f"- subnet: {runtime.INGRESS}\n", compose)
        for service, address in (("gateway", runtime.GATEWAY_IP), ("backend", runtime.BACKEND_IP)):
            block = re.split(r"\n  \S", compose.split(f"\n  {service}:\n")[1], maxsplit=1)[0]
            self.assertIn(f"      ingress:\n        ipv4_address: {address}\n", block)
        self.assertIn(f"reverse_proxy {runtime.BACKEND_IP}:8080 {{", (smoke.HOST / "Caddyfile").read_text())
