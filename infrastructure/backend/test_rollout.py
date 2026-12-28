import base64
import fcntl
import importlib.util
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import deploy
from host import rollout, runtime as rt
from preflight import Refusal
from test_preflight import inputs, digest


PROJECT_TOKEN = "phc_" + "a" * 24
REVISION = "a" * 40


def request():
    receipt, manifest, evidence = inputs()
    result = {k: evidence[k] for k in ("review", "target")}
    result.update(action="rollout", receipt=base64.b64encode(receipt).decode(),
                  manifest=base64.b64encode(manifest).decode())
    return result, evidence


class RolloutTest(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (self.root / "postgres").mkdir()
        ca = self.root / "root.crt"
        ca.write_bytes(b"synthetic ca")
        private = self.root / "private"
        private.mkdir(mode=0o700)
        self.hosted = private / "hosted.json"
        self.settings = {"trusted_peer": rt.GATEWAY_IP, "allowed_emails": "all",
                         "smtp": {"password": "synthetic", "sender": "sync@example.test"}}
        self.enterContext(patch.object(rollout, "HOSTED_OWNER", (os.geteuid(), os.getegid())))
        self.write_hosted()
        self.enterContext(patch.multiple(rt, ROOT=self.root, PRIVATE=private, CA=ca, GATE=self.root))
        self.enterContext(patch.multiple(rollout, OPEN=self.root / "admit", JOURNAL=self.root / "state"))
        self.req, fixture = request()
        target = self.req["target"]
        self.volume = target["volume_id"]
        self.target = {k: v for k, v in target.items() if k not in rollout.DB_IDS}
        self.db = dict(rollout.take(fixture["live"]["store"], (*rollout.FORMAT, *rollout.DB_IDS)),
                       namespace="a" * 64)
        self.state = dict(operation="settled", current=fixture["current"], previous=fixture["previous"],
                          delivery_revision="c" * 40, older=[], namespace=self.db["namespace"], ca_sha256=rollout.pf.sha256(ca.read_bytes()))
        self.new_cid = "6" * 64
        self.stack = Mock()
        self.stack.observe.side_effect = [(self.state["current"]["container_id"], self.db),
                                          (self.new_cid, self.db)]
        self.enterContext(patch.object(rt, "Stack", return_value=self.stack))
        self.enterContext(patch.object(rt, "binding", return_value=self.target))
        self.enterContext(patch.object(rollout.shutil, "disk_usage", return_value=Mock(free=3_000_000_000)))
        self.site = self.enterContext(patch.object(rt, "site", return_value=["download", "update"]))
        self.archive = self.root / "backend.tar"
        self.archive.write_bytes(b"installed")
        self.staged = self.root / "candidate.tar"
        self.staged.write_bytes(b"candidate")
        self.cache = self.enterContext(patch.object(rt, "cache_image", return_value=self.staged))
        self.enterContext(patch.object(rollout, "SUCCESS", self.root / "last-success"))
        self.backup = self.enterContext(patch.object(rollout, "configure_backup"))
        rollout.publish(self.state)
        self.req.update(expected=rollout.inspect(self.volume, "rollout"), revision=self.req["review"]["source_sha"])

    def write_hosted(self, **overrides):
        data = json.dumps(dict(self.settings, **overrides), separators=(",", ":")).encode()
        rt.write(self.hosted, data, 0o400, owner=rollout.HOSTED_OWNER)
        return data

    def test_hosted_updates_preserve_the_private_admin_setting(self):
        settings = dict(self.settings, admin_email="operator@example.test")
        self.write_hosted(**settings)
        for token in (PROJECT_TOKEN, None):
            rollout.install_hosted(rollout.hosted_update(token))
            expected = dict(settings, posthog_token=token) if token else settings
            self.assertEqual(json.loads(self.hosted.read_bytes()), expected)
            self.assertIsNone(rollout.hosted_update(token))
            self.assertEqual(self.hosted.stat().st_mode & 0o777, 0o400)

    def test_installs_posthog_only_in_private_settings_before_start(self):
        def starting():
            self.assertFalse(rollout.OPEN.exists())
            self.assertEqual(json.loads(self.hosted.read_bytes()), dict(self.settings, posthog_token=PROJECT_TOKEN))
            self.assertEqual(self.hosted.stat().st_mode & 0o777, 0o400)
            self.assertNotIn(PROJECT_TOKEN, rollout.JOURNAL.read_text())

        self.stack.start.side_effect = starting
        with patch.object(os, "fchown", wraps=os.fchown) as owner:
            rollout.deploy(dict(self.req, posthog_token=PROJECT_TOKEN), self.volume)
            owner.assert_called_once()
            self.assertEqual(owner.call_args.args[1:], rollout.HOSTED_OWNER)
        self.assertNotIn(PROJECT_TOKEN, rollout.JOURNAL.read_text())
        self.assertNotIn(PROJECT_TOKEN, json.dumps(rollout.inspect(self.volume, "rollout")))

    def test_stopped_service_can_disable_analytics_without_replacing_the_image(self):
        self.write_hosted(posthog_token=PROJECT_TOKEN)
        with self.assertRaisesRegex(Refusal, "journal"):
            rollout.disable_analytics(self.volume)
        self.assertIn("posthog_token", json.loads(self.hosted.read_bytes()))
        rollout.close()
        rollout.save(self.state, "stopped")
        with patch.object(rt, "stopped_store", return_value=self.db):
            rollout.disable_analytics(self.volume)
            rollout.disable_analytics(self.volume)
        self.assertEqual(json.loads(self.hosted.read_bytes()), self.settings)
        self.assertEqual(rollout.read("stopped"), self.state)
        self.assertFalse(rollout.OPEN.exists())
        self.stack.start.assert_not_called()

    def test_disabled_delivery_removes_only_the_token(self):
        self.write_hosted(posthog_token=PROJECT_TOKEN)
        rollout.deploy(dict(self.req, posthog_token=None), self.volume)
        self.assertEqual(json.loads(self.hosted.read_bytes()), self.settings)
        self.assertEqual(self.hosted.stat().st_mode & 0o777, 0o400)

    def test_receiver_refuses_invalid_token_before_staging_or_closing(self):
        for token in ("phx_" + "a" * 24, "phc_short", True):
            with self.assertRaisesRegex(Refusal, "PostHog"):
                rollout.deploy(dict(self.req, posthog_token=token), self.volume)
            self.stack.observe.side_effect = [(self.state["current"]["container_id"], self.db)]
        self.cache.assert_not_called()
        self.assertTrue(rollout.OPEN.exists())
        self.assertEqual(json.loads(self.hosted.read_bytes()), self.settings)

    def test_oversized_hosted_update_cannot_interrupt_the_running_service(self):
        size = len(self.write_hosted(smtp={"password": ""}))
        original = self.write_hosted(smtp={"password": "x" * (rollout.pf.MAX_JSON_BYTES - size)})
        with self.assertRaisesRegex(Refusal, "64 KiB"):
            rollout.deploy(dict(self.req, posthog_token=PROJECT_TOKEN), self.volume)
        self.cache.assert_not_called()
        self.assertTrue(rollout.OPEN.exists())
        self.assertEqual(self.hosted.read_bytes(), original)

    def test_failed_config_install_preserves_file_and_keeps_admission_closed(self):
        original = self.hosted.read_bytes()
        with patch.object(os, "fchown", side_effect=OSError("ownership")), self.assertRaises(OSError):
            rollout.deploy(dict(self.req, posthog_token=PROJECT_TOKEN), self.volume)
        self.assertEqual(self.hosted.read_bytes(), original)
        self.assertEqual(list(self.hosted.parent.iterdir()), [self.hosted])
        self.assertFalse(rollout.OPEN.exists())
        self.stack.start.assert_not_called()

    def test_selection_is_fenced_against_concurrent_changes(self):
        for change in ({"generation": "other"}, {"revision": "b" * 40}, {"image": "unrelated"}):
            with patch.dict(self.req["expected"], change), self.assertRaisesRegex(Refusal, "selection"):
                rollout.deploy(self.req, self.volume)
        with patch.dict(self.req, revision="b" * 40), self.assertRaisesRegex(Refusal, "source"):
            rollout.deploy(self.req, self.volume)
        self.cache.assert_not_called()
        self.assertTrue(rollout.OPEN.exists())

    def receiver(self):
        spec = importlib.util.spec_from_file_location("receiver", Path(__file__).with_name("backend-host.py"))
        receiver = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(receiver)
        receiver.LOCK = self.root / "lock"
        return receiver

    def test_exclusive_target_lock_rejects_parallel_operations_before_reading_input(self):
        receiver = self.receiver()
        with receiver.LOCK.open("a") as owner, patch.object(os, "geteuid", return_value=0), patch.object(os, "umask"):
            fcntl.flock(owner, fcntl.LOCK_EX | fcntl.LOCK_NB)
            for args in (["deploy"], ["fence", self.volume, rt.ingress_scope()], ["resume", self.volume, "a" * 64]):
                with self.assertRaisesRegex(Refusal, "lock"):
                    receiver.main(args)
        self.stack.start.assert_not_called()

    def test_closed_admission_cannot_be_reopened_by_an_update(self):
        rollout.close()
        with self.assertRaisesRegex(Refusal, "unresolved"):
            rollout.deploy(self.req, self.volume)
        self.cache.assert_not_called()

    def test_only_first_install_can_initialize_and_it_restarts_normally(self):
        self.req.update(action="bootstrap", target=self.target, expected={"target": self.target})
        rollout.close()
        rollout.save({"target": self.target, "previous": None, "older": []}, "prepared")
        self.stack.observe.side_effect = [(self.new_cid, self.db)]
        rollout.deploy(self.req, self.volume)
        self.assertEqual(self.stack.start.call_count, 2)
        self.assertEqual(self.stack.start.call_args_list[0].kwargs, {"initialize": True})
        self.assertEqual(self.stack.start.call_args_list[1].kwargs, {})
        self.backup.assert_called_once_with(self.db["namespace"])
        self.assertTrue(rollout.OPEN.exists())
        self.assertFalse((self.root / "public").exists())
        self.assertEqual(rollout.read("settled")["current"]["target"]["database_oid"], "1004")
        with self.assertRaises(Refusal):
            rollout.deploy(self.req, self.volume)
        self.cache.assert_called_once()

    def test_public_activation_checks_backup_and_preserves_the_gate_on_replacement(self):
        marker = self.root / "public"
        self.assertFalse(marker.exists())
        with patch.object(rt, "run"), patch.object(rt, "public_probe") as probe, \
                patch.object(rollout, "monitor", side_effect=Refusal("missing backup")), \
                self.assertRaisesRegex(Refusal, "missing backup"):
            rollout.open_public(self.volume)
        self.assertFalse(marker.exists())
        probe.assert_not_called()
        self.stack.observe.side_effect = [(self.state["current"]["container_id"], self.db)] * 2 + [
            (self.new_cid, self.db)]
        with patch.object(rt, "run"), patch.object(rt, "public_probe") as probe, patch.object(rollout, "monitor"):
            rollout.open_public(self.volume)
            self.assertEqual([call.args for call in probe.call_args_list], [("503",), ("401",)])
            self.assertTrue(marker.exists())
            self.stack.compose.side_effect = lambda *args: self.assertFalse(marker.exists())
            rollout.deploy(self.req, self.volume)
            self.assertTrue(marker.is_file())
            rollout.close()
            self.assertFalse(marker.exists())

    def test_public_probe_failure_closes_both_routes_and_blocks_updates(self):
        with patch.object(rt, "public_probe", side_effect=[None, Refusal("wrong route")]), \
                self.assertRaisesRegex(Refusal, "wrong route"):
            rollout.publish(dict(self.state, public=True))
        self.assertFalse((self.root / "public").exists())
        self.assertFalse(rollout.OPEN.exists())
        with self.assertRaisesRegex(Refusal, "unresolved"):
            rollout.inspect(self.volume, "rollout")

    def test_failed_certificate_check_preserves_the_unpublished_state(self):
        with patch.object(rt, "run"), patch.object(rt, "public_probe", side_effect=Refusal("TLS")), \
                patch.object(rollout, "monitor"), self.assertRaisesRegex(Refusal, "TLS"):
            rollout.open_public(self.volume)
        self.assertNotIn("public", rollout.read("settled"))
        self.assertFalse((self.root / "public").exists())
        self.assertTrue(rollout.OPEN.is_file())

    def test_bootstrap_refuses_retained_database(self):
        self.req.update(action="bootstrap", target=self.target, expected={"target": self.target})
        rollout.save({"target": self.target, "previous": None, "older": []}, "prepared")
        (self.root / "postgres/PG_VERSION").touch()
        with self.assertRaises(Refusal):
            rollout.deploy(self.req, self.volume)
        self.cache.assert_not_called()

    def test_failed_image_staging_does_not_interrupt_the_running_service(self):
        self.cache.side_effect = Refusal("registry")
        with self.assertRaisesRegex(Refusal, "registry"):
            rollout.deploy(dict(self.req, posthog_token=PROJECT_TOKEN), self.volume)
        self.assertEqual(json.loads(self.hosted.read_bytes()), self.settings)
        self.stack.compose.assert_not_called()
        self.assertEqual(rollout.read("settled"), self.state)
        self.assertEqual(self.archive.read_bytes(), b"installed")
        self.assertTrue(rollout.OPEN.exists())

    def test_staged_image_cannot_consume_the_store_reserve(self):
        with patch.object(rollout.shutil, "disk_usage", side_effect=[Mock(free=3_000_000_000), Mock(free=1)]):
            with self.assertRaisesRegex(Refusal, "storage"):
                rollout.deploy(self.req, self.volume)
        self.assertFalse(self.staged.exists())
        self.stack.compose.assert_not_called()
        self.assertTrue(rollout.OPEN.exists())
        self.assertEqual(self.archive.read_bytes(), b"installed")

    def test_rollout_stages_before_closing_and_records_predecessor(self):
        current = rollout.take(self.state["current"], ("image_ref", "image_id"))
        self.state["publication"] = dict(self.req["review"], source_sha=self.state["delivery_revision"],
                                         image_ref=current["image_ref"],
                                         qualification=dict(self.req["review"]["qualification"], **current))
        rollout.publish(self.state)

        def stop(*args):
            self.cache.assert_called_once()
            self.assertEqual(self.archive.read_bytes(), b"installed")
            self.assertFalse(rollout.OPEN.exists())
            self.assertEqual(rollout.read("pending")["candidate"], self.req["review"]["image_ref"])
        self.stack.compose.side_effect = stop
        rollout.deploy(self.req, self.volume)
        self.stack.compose.assert_called_once_with("stop", "gateway", "backend")
        self.assertEqual(self.archive.read_bytes(), b"candidate")
        result = rollout.read("settled")
        self.assertTrue(rollout.OPEN.exists())
        self.assertEqual(result["current"]["container_id"], self.new_cid)
        self.assertEqual(result["previous"], self.state["current"])
        self.assertEqual(result["delivery_revision"], self.req["revision"])
        self.assertEqual(result["publication"], self.req["review"])
        self.assertEqual(result["previous_publication"], self.state["publication"])
        self.assertEqual(result["older"], [self.state["previous"]["image_ref"]])
        self.stack.start.assert_called_once_with()
        self.backup.assert_not_called()

    def test_rejects_rollback_before_staging_even_with_saved_publication(self):
        self.state["previous_publication"] = self.req["review"]
        self.state["previous"].update(rollout.take(self.req["review"]["qualification"], ("image_ref", "image_id")))
        rollout.publish(self.state)
        hosted = self.write_hosted(posthog_token=PROJECT_TOKEN)
        with self.assertRaisesRegex(Refusal, "Unknown deployment action"):
            rollout.inspect(self.volume, "rollback")
        with self.assertRaisesRegex(Refusal, "Unknown deployment action"):
            rollout.deploy(dict(self.req, action="rollback"), self.volume)
        self.cache.assert_not_called()
        self.assertEqual(rollout.read("settled"), self.state)
        self.assertEqual(self.hosted.read_bytes(), hosted)
        self.assertTrue(rollout.OPEN.exists())

    def test_rollout_requires_publication_from_the_delivery_revision(self):
        with self.assertRaisesRegex(Refusal, "publication source"):
            rollout.deploy(dict(self.req, revision="d" * 40), self.volume)
        self.cache.assert_not_called()

    def test_target_or_store_drift_prevents_mutation(self):
        for change in ({"namespace": "x"}, {"catalog_fingerprint": "x"}, {"pg_system_id": "99"}):
            self.stack.observe.side_effect = [(self.state["current"]["container_id"], {**self.db, **change})]
            with self.assertRaises(Refusal):
                rollout.deploy(self.req, self.volume)
        self.cache.assert_not_called()
        self.assertTrue(rollout.OPEN.exists())

    def test_failed_probe_and_changed_feed_keep_subsequent_writes_blocked(self):
        for error in ("probe", "feed"):
            rollout.publish(self.state)
            self.stack.start.side_effect = Refusal("probe") if error == "probe" else None
            self.site.side_effect = ["before", "after"]
            self.stack.observe.side_effect = [(self.state["current"]["container_id"], self.db),
                                              (self.new_cid, self.db)]
            with self.assertRaises(Refusal):
                rollout.deploy(self.req, self.volume)
            self.assertFalse(rollout.OPEN.exists())
            self.assertEqual(self.archive.read_bytes(), b"installed")
            with self.assertRaisesRegex(Refusal, "journal"):
                rollout.deploy(self.req, self.volume)
        self.assertEqual(self.cache.call_count, 2)

    def test_handoff_preserves_ledger_but_rebinds_host_and_running_container(self):
        self.target.update(server_id="5001", host_key_sha256=digest("1"))
        self.state.update(heads="heads", stay_stopped=False)
        self.stack.observe.side_effect = [(self.new_cid, self.db)]
        with patch.object(rollout, "install_access"), patch.object(rt, "run"), \
                patch.object(rt, "container"), patch.object(rollout, "heads", return_value="heads"):
            rollout.reopen(self.state, self.volume, handoff=True)
        result = rollout.read("settled")
        self.assertEqual(result["current"]["target"]["server_id"], "5001")
        self.assertEqual(result["previous"]["target"], result["current"]["target"])
        self.assertEqual(result["current"]["container_id"], self.new_cid)
        self.assertEqual(result["namespace"], self.db["namespace"])

    def ingress_fixture(self):
        receiver = self.receiver()
        volume = self.root / "volume-id"
        volume.write_text(self.volume)
        self.enterContext(patch.object(rollout, "VOLUME", volume))
        self.enterContext(patch.object(os, "geteuid", return_value=0))
        self.enterContext(patch.object(os, "umask"))
        self.enterContext(patch.object(rt, "mount"))
        self.enterContext(patch.object(rt, "mounted"))
        self.enterContext(patch.object(rt, "container"))
        self.enterContext(patch.object(rt, "stopped_store", return_value=self.db))
        self.enterContext(patch.object(rollout, "install_access", side_effect=volume.write_text))
        self.heads = self.enterContext(patch.object(rollout, "heads", return_value="heads"))
        self.commands = self.enterContext(patch.object(rt, "run", return_value="inactive"))
        self.enterContext(patch.object(rt, "public_probe"))
        self.output = self.enterContext(patch("builtins.print"))
        self.cli = lambda *args: receiver.main(list(args))
        self.cid = self.state["current"]["container_id"]
        self.stack.observe.side_effect = lambda: (self.cid, self.db)
        host = self.root / "host"
        host.mkdir()
        (host / "compose.yaml").write_bytes((rt.HERE / "compose.yaml").read_bytes())
        self.enterContext(patch.object(rt, "HERE", host))
        (self.root / "image-provenance").write_text("source_revision=" + REVISION + "\n")
        self.admin = self.proxy("admin")
        self.sync = self.proxy("sync")
        self.enterContext(patch.multiple(rt, SYNC_SCOPE=self.sync, ADMIN_SCOPE=self.admin))
        self.approval = f"admin-v1:{REVISION}:{self.sync}:{self.admin}"
        for record in ("current", "previous"):
            self.state[record]["target"]["ingress_scope_sha256"] = self.sync
        self.state["public"] = True
        rollout.publish(self.state)

    def proxy(self, name):
        for path in ("Caddyfile", "sync.caddy"):
            (rt.HERE / path).write_text(name + " " + path)
        scope = rt.ingress_scope()
        self.target["ingress_scope_sha256"] = scope
        return scope

    def move(self, destination, approval, host):
        scope = self.admin if destination == "admin" else self.sync
        for action in ("verify-ingress", "fence"):
            self.cli(action, self.volume, scope, approval)
        self.cli("suspend", self.volume, scope, rollout.pf.sha256(b"inactive"), approval)
        token = self.output.call_args.args[0]
        self.assertEqual(token, rollout.suspended_token())
        self.assertEqual(rollout.read("suspended")["ingress_transition"], approval)
        self.assertFalse(rollout.OPEN.exists())
        self.assertFalse((rt.GATE / "public").exists())
        rollout.VOLUME.unlink()
        self.target.update(server_id=host, host_key_sha256=digest(host[0]))
        self.cid = host[0] * 64
        self.proxy(destination)
        self.cli("scope", approval)
        self.assertEqual(self.output.call_args.args, (scope,))
        return token

    def test_approved_ingress_round_trip_preserves_publication_and_stopped_state(self):
        self.ingress_fixture()
        token = self.move("admin", self.approval, "5001")
        self.cli("resume", self.volume, token, self.approval)
        active = rollout.check(self.volume)
        self.assertNotIn("ingress_transition", active)
        self.assertTrue((rt.GATE / "public").exists())
        self.assertNotEqual(active["current"]["journal_generation"], self.state["current"]["journal_generation"])
        for record in ("current", "previous"):
            self.assertEqual(active[record]["target"], {**self.state[record]["target"], **self.target})
            self.assertEqual(active[record]["image_ref"], self.state[record]["image_ref"])
        self.cli("stop", self.volume)
        rollback_revision = "b" * 40
        (self.root / "image-provenance").write_text("source_revision=" + rollback_revision + "\n")
        reverse = f"admin-v1:{rollback_revision}:{self.admin}:{self.sync}"
        token = self.move("sync", reverse, "6001")
        self.cli("resume", self.volume, token, reverse)
        self.cli("target", self.volume)
        self.assertEqual(json.loads(self.output.call_args.args[0]), {**self.req["target"], **self.target})
        self.assertTrue(rollout.inspect(self.volume, "rollout")["paused"])
        self.assertFalse(rollout.OPEN.exists())
        self.assertFalse((rt.GATE / "public").exists())
        self.stack.start.assert_called_once_with()
        self.stack.start_database.assert_called_once_with()
        self.assertEqual(self.backup.call_count, 2)
        self.cli("start", self.volume)
        self.assertTrue((rt.GATE / "public").exists())

    def test_unapproved_or_unrelated_changes_never_freeze_or_suspend(self):
        self.ingress_fixture()
        for approval in (None, "", self.approval + " ", self.approval.replace("v1", "v2"),
                         self.approval.replace(self.sync, self.admin), self.approval.replace(self.admin, digest("f")),
                         f"admin-v1:{REVISION}:{self.admin}:{self.sync}"):
            with self.assertRaises(Refusal):
                rollout.fence(self.volume, self.admin, approval=approval)
        foreign = digest("f")
        with self.assertRaises(Refusal):
            rollout.fence(self.volume, foreign, approval=f"admin-v1:{REVISION}:{self.sync}:{foreign}")
        self.write_hosted(admin_email="operator@example.test")
        for verified in (None, rollout.pf.sha256(b"inactive")):
            with self.assertRaisesRegex(Refusal, "disabled"):
                rollout.fence(self.volume, self.admin, verified, self.approval)
        self.write_hosted()
        self.proxy("other")
        with self.assertRaises(Refusal):
            rollout.fence(self.volume, self.admin, approval=f"admin-v1:{REVISION}:{rt.ingress_scope()}:{self.admin}")
        (rt.HERE / "compose.yaml").write_text("other")
        with self.assertRaises(Refusal):
            rollout.fence(self.volume, self.sync, approval=f"admin-v1:{REVISION}:{rt.ingress_scope()}:{self.sync}")
        self.assertFalse(any(c.args[-1] == "freeze" for c in self.commands.call_args_list))
        self.assertEqual(rollout.read("settled"), self.state)
        self.assertTrue(rollout.OPEN.exists())
        self.stack.compose.assert_not_called()

    def test_resume_requires_exact_suspension_revision_routes_and_target(self):
        self.ingress_fixture()
        token = self.move("admin", self.approval, "5001")
        for approval in (None, self.approval.replace(self.admin, digest("f"))):
            with self.assertRaisesRegex(Refusal, "approval"):
                rollout.resume(self.volume, token, approval)
        self.proxy("other")
        with self.assertRaisesRegex(Refusal, "proxy"):
            rollout.resume(self.volume, token, self.approval)
        self.proxy("admin")
        for key in ("project_id", "compose_service", "compose_project", "volume_id", "storage_mount"):
            with patch.dict(self.target, {key: self.target[key] + "1"}), self.assertRaisesRegex(Refusal, "target"):
                rollout.resume(self.volume, token, self.approval)
        (self.root / "image-provenance").write_text("source_revision=" + "b" * 40 + "\n")
        with self.assertRaisesRegex(Refusal, "revision"):
            rollout.resume(self.volume, token, self.approval)
        state = rollout.read("suspended")
        del state["ingress_transition"]
        rollout.save(state, "suspended")
        with self.assertRaisesRegex(Refusal, "receipt"):
            rollout.resume(self.volume, token, self.approval)
        with self.assertRaisesRegex(Refusal, "approval"):
            rollout.resume(self.volume, rollout.suspended_token(), self.approval)
        self.assertFalse(rollout.OPEN.exists())
        self.stack.start.assert_not_called()
        self.stack.start_database.assert_not_called()

    def test_ingress_drift_during_startup_cannot_reopen_admission(self):
        self.ingress_fixture()
        token = self.move("admin", self.approval, "5001")
        self.stack.start.side_effect = lambda: self.proxy("changed")
        rt.binding.side_effect = lambda volume: self.target.copy()
        with self.assertRaisesRegex(Refusal, "target changed"):
            rollout.resume(self.volume, token, self.approval)
        self.assertFalse(rollout.OPEN.exists())
        self.assertFalse((rt.GATE / "public").exists())
        self.backup.assert_not_called()

    def test_changed_heads_leave_the_ingress_handoff_unresolved_and_closed(self):
        self.ingress_fixture()
        token = self.move("admin", self.approval, "5001")
        self.heads.return_value = "other"
        with self.assertRaisesRegex(Refusal, "store"):
            rollout.resume(self.volume, token, self.approval)
        self.assertEqual(rollout.read("resuming")["current"]["target"], self.state["current"]["target"])
        self.assertFalse(rollout.OPEN.exists())
        self.assertFalse((rt.GATE / "public").exists())
        self.backup.assert_not_called()
        with self.assertRaises(Refusal):
            rollout.resume(self.volume, token, self.approval)

    def test_configuration_or_backup_conflict_precedes_freeze_and_shutdown(self):
        with patch.object(rt, "run") as run:
            with self.assertRaisesRegex(Refusal, "configuration"):
                rollout.fence(self.volume, digest("f"))
            run.assert_not_called()
            for status in ("activating", "failed", "busy"):
                self.stack.observe.side_effect = [(self.state["current"]["container_id"], self.db)]
                run.return_value = status
                with (self.root / "transfer.lock").open("a") as owner:
                    if status == "busy":
                        fcntl.flock(owner, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    with self.assertRaisesRegex(Refusal, "backup"):
                        rollout.fence(self.volume, rt.ingress_scope())
                self.assertEqual(rollout.read("settled"), self.state)
                self.assertTrue(rollout.OPEN.exists())
                self.assertTrue(all(call.args[1] in ("show", "is-active") for call in run.call_args_list))
            self.stack.compose.assert_not_called()

    def test_transfer_lock_covers_publication_freeze_and_suspension(self):
        def assert_locked(*args):
            with (self.root / "transfer.lock").open("a") as backup, self.assertRaises(BlockingIOError):
                fcntl.flock(backup, fcntl.LOCK_EX | fcntl.LOCK_NB)

        def run(*args):
            if args[-1] in ("freeze", "evidence"):
                assert_locked()
                return "proof"
            return "inactive"

        with patch.object(rt, "run", side_effect=run) as commands, \
                patch.object(rollout, "suspend", side_effect=assert_locked) as suspend:
            self.stack.observe.side_effect = [(self.state["current"]["container_id"], self.db)] * 4
            scope = rt.ingress_scope()
            rollout.fence(self.volume, scope)
            commands.assert_called_with("/usr/local/lib/situate/state.sh", "freeze")
            with self.assertRaisesRegex(Refusal, "publication changed"):
                rollout.fence(self.volume, scope, digest("f"))
            with (self.root / "transfer.lock").open("a") as backup:
                fcntl.flock(backup, fcntl.LOCK_EX | fcntl.LOCK_NB)
                with self.assertRaisesRegex(Refusal, "backup"):
                    rollout.fence(self.volume, scope, rollout.pf.sha256(b"proof"))
            suspend.assert_not_called()
            self.assertTrue(rollout.OPEN.exists())
            rollout.fence(self.volume, scope, rollout.pf.sha256(b"proof"))
            suspend.assert_called_once_with(self.state)

    def test_stopped_store_survives_boot_and_handoff_until_explicit_start(self):
        rollout.close()
        rollout.save(self.state, "stopped")
        with patch.object(rt, "stopped_store", return_value=self.db), patch.object(rt, "run"), \
                patch.object(rt, "container"), patch.object(rollout, "heads", return_value="heads"), \
                patch.object(rollout, "install_access"), patch.object(rollout, "suspended_token", return_value="token"), \
                patch("builtins.print"):
            rollout.reopen(rollout.read("stopped"), self.volume)
            self.assertTrue(rollout.inspect(self.volume, "rollout")["paused"])
            rollout.suspend(rollout.check(self.volume))
            self.target.update(server_id="5001", host_key_sha256=digest("1"))
            rollout.reopen(rollout.read("suspended"), self.volume, handoff=True)
            self.assertEqual(rollout.check(self.volume)["operation"], "stopped")
            self.assertEqual(self.stack.start_database.call_count, 2)
            self.assertEqual(self.backup.call_count, 2)
            self.stack.start.assert_not_called()
            self.assertFalse(rollout.OPEN.exists())
            self.stack.observe.side_effect = [(self.new_cid, self.db)]
            rollout.reopen(rollout.read("stopped"), self.volume, activate=True)
            self.stack.start.assert_called_once_with()
            self.assertTrue(rollout.OPEN.is_file())

    def test_monitor_reports_capacity_and_missed_backups(self):
        volume = self.root / "volume-id"
        volume.write_text(self.volume)
        marker = self.root / "last-success"
        with patch.multiple(rollout, VOLUME=volume, SUCCESS=marker), patch.object(rt, "mounted"), \
                patch.object(rt, "run"), patch.object(rt, "container"), patch.object(rt, "sql") as sql:
            sql.return_value = "t"
            with self.assertRaisesRegex(Refusal, "26 hours"):
                rollout.monitor()
            marker.touch()
            rollout.monitor()
            sql.return_value = "f"
            with self.assertRaisesRegex(Refusal, "quota"):
                rollout.monitor()

    def test_missing_mount_and_bad_handoff_digest_never_start_postgres(self):
        with patch.object(rt, "volume_device", return_value="block"), patch.object(rt, "run", return_value="wrong"):
            with self.assertRaises(Refusal):
                rt.mounted("21")
        with patch.object(rollout, "VOLUME", self.root / "absent"), patch.object(rt, "mount"), \
                patch.object(rollout, "suspended_token", return_value="b" * 64):
            with self.assertRaises(Refusal):
                rollout.resume("21", "a" * 64)
        self.stack.start.assert_not_called()


class RuntimeTest(unittest.TestCase):
    def test_checked_out_proxy_and_compose_bytes_match_a_reviewed_scope(self):
        self.assertNotEqual(rt.SYNC_SCOPE, rt.ADMIN_SCOPE)
        self.assertIn(rt.ingress_scope(), (rt.SYNC_SCOPE, rt.ADMIN_SCOPE))

    def test_binding_uses_the_installed_enrollment_identity_probe(self):
        with patch.object(rt, "mounted"), patch.object(Path, "read_text", side_effect=[
            "ssh-ed25519 " + "A" * 68, "project", "ssh-ed25519 " + "A" * 68,
        ]), patch.object(rt, "run", side_effect=["x86_64", "42", "x86_64", "invalid"]) as run:
            self.assertEqual(rt.binding("12")["server_id"], "42")
            run.assert_called_with("/usr/bin/python3", "-I", rt.HERE.parent / "host-enrollment.py",
                                   "--instance-id", timeout=10)
            with self.assertRaisesRegex(Refusal, "instance ID"):
                rt.binding("12")

    def test_external_keys_are_private_distinct_and_never_regenerated(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(rt, "PRIVATE", Path(directory)):
            path = rt.PRIVATE / "keys.json"
            with self.assertRaises(Refusal):
                rt.runtime_keys()
            self.assertFalse(path.exists())
            keys = dict(CODE_KEY="a" * 64, DB_PASSWORD="b" * 64, PROBE_KEY="c" * 64)
            path.write_text(json.dumps(keys))
            path.chmod(0o644)
            with self.assertRaises(Refusal):
                rt.runtime_keys()
            path.chmod(0o600)
            for invalid in ({}, dict(keys, CODE_KEY=keys["PROBE_KEY"]), dict(keys, DB_PASSWORD="short")):
                path.write_text(json.dumps(invalid))
                with self.assertRaises(Refusal):
                    rt.runtime_keys()
                self.assertEqual(json.loads(path.read_bytes()), invalid)
            path.write_text(json.dumps(keys))
            for image in ("1", "2"):
                env = rt.Stack({"image_id": "sha256:" + image * 64,
                                "image_ref": deploy.pf.IMAGE + "@sha256:" + "f" * 64}).env
                self.assertEqual(rollout.take(env, keys), keys)
            self.assertEqual(json.loads(path.read_bytes()), keys)

    def test_image_store_identity_preserves_the_qualified_config_tag(self):
        req, _ = request()
        record = req["review"]["qualification"]
        ref, config = record["image_ref"], record["image_id"]
        tag = "situate-backend-verified:" + config[7:]
        with patch.object(rt, "runtime_keys", return_value={}):
            stack = rt.Stack(record)
        self.assertEqual(stack.env["BACKEND_ID"], config[7:])
        for identity in (config, deploy.pf.image_digest(ref)):
            with self.subTest(identity=identity), patch.object(rt, "run", return_value=identity + " linux/amd64") as run:
                self.assertEqual(rt.cache_image(ref, config), rt.ROOT / "candidate.tar")
                self.assertEqual(stack.engine_id(), identity)
                self.assertEqual(run.call_args.args[-1], tag)
                self.assertIn(("docker", "tag", ref, tag), [call.args for call in run.call_args_list])

    def test_wrong_digest_architecture_or_changed_tag_cannot_be_archived(self):
        req, _ = request()
        record = req["review"]["qualification"]
        ref, config = record["image_ref"], record["image_id"]
        manifest = deploy.pf.image_digest(ref)
        valid = manifest + " linux/amd64"
        for pulled, tagged in [
            ("sha256:" + "0" * 64 + " linux/amd64", valid),
            (manifest + " linux/arm64", valid),
            (valid, config + " linux/amd64"),
            (valid, "sha256:" + "0" * 64 + " linux/amd64"),
        ]:
            with patch.object(rt, "run", side_effect=["", pulled, "", tagged]) as run, self.assertRaises(Refusal):
                rt.cache_image(ref, config)
            self.assertFalse(any("save" in call.args for call in run.call_args_list))

    def test_only_the_gateway_can_write_to_the_shared_socket_directory(self):
        def mount(source, destination, writable=False):
            return dict(Type="bind", Source=str(source), Destination=destination, RW=writable)

        edge = dict(Image="caddy", Mounts=[mount(rt.HERE / "sync.caddy", "/etc/caddy/sync.caddy"),
                                          mount(rt.SOCKET.parent, "/run/sync")])
        gateway = dict(Image="caddy", Mounts=[mount(rt.SOCKET.parent, "/run/sync", True),
                                             mount(rt.GATE, "/gate")])
        with patch.object(rt, "container", return_value=edge), patch.object(Path, "is_socket", return_value=True), \
                patch.object(Path, "stat", return_value=Mock(st_uid=0, st_mode=0o600)):
            rt.verify_edge(gateway)
            for service in (edge, gateway):
                for mountpoint in service["Mounts"]:
                    with patch.dict(mountpoint, RW=not mountpoint["RW"]), self.assertRaisesRegex(Refusal, "mount"):
                        rt.verify_edge(gateway)
            with patch.dict(edge, Image="other"), self.assertRaisesRegex(Refusal, "proxy"):
                rt.verify_edge(gateway)

    def test_checks_gateway_route_and_both_pinned_image_ids(self):
        pg = {"Image": "pg"}
        gateway = {
            "Image": "caddy",
            "Mounts": [{"Source": str(rt.HERE / "Caddyfile"), "Destination": "/etc/caddy/Caddyfile",
                        "Type": "bind", "RW": False}],
            "HostConfig": {"PortBindings": {"9443/tcp": []}},
            "NetworkSettings": {"Ports": {"9443/tcp": [{"HostIp": "127.0.0.1", "HostPort": "25443"}]}},
        }
        def inspect(*args):
            return args[-1].split("@")[0].replace("postgres:17-alpine", "pg")
        with patch.object(rt, "run", side_effect=inspect):
            rt.verify_dependencies(pg, gateway)
            for image in (pg, gateway):
                with patch.dict(image, Image="wrong"), self.assertRaisesRegex(Refusal, "image"):
                    rt.verify_dependencies(pg, gateway)
            with patch.dict(gateway["Mounts"][0], RW=True), self.assertRaisesRegex(Refusal, "configuration"):
                rt.verify_dependencies(pg, gateway)
            gateway["HostConfig"]["PortBindings"]["443/tcp"] = []
            with self.assertRaisesRegex(Refusal, "port binding"):
                rt.verify_dependencies(pg, gateway)


class DeliveryTest(unittest.TestCase):
    def setUp(self):
        self.req, _ = request()
        review = self.req["review"]
        qualified = review["qualification"]
        self.env = dict(BACKEND_ACTION="rollout", GITHUB_RUN_ID="42", GITHUB_RUN_ATTEMPT="1",
                        GITHUB_WORKFLOW_REF=f"{deploy.REPO}/{deploy.DEPLOY}@refs/heads/main",
                        GITHUB_SHA=review["source_sha"], GITHUB_EVENT_NAME="push",
                        GITHUB_SERVER_URL="https://github.com", GITHUB_REF="refs/heads/main",
                        GITHUB_REPOSITORY=deploy.REPO, BACKEND_IMAGE=review["image_ref"],
                        BACKEND_IMAGE_ID=qualified["image_id"], BACKEND_RECEIPT_SHA256=review["receipt_sha256"],
                        BACKEND_FORMAT=json.dumps(rollout.take(qualified, rollout.FORMAT)),
                        BACKEND_VOLUME_ID=self.req["target"]["volume_id"], BACKEND_TARGET=json.dumps(self.req["target"]),
                        BACKEND_HOST_CA="ssh-ed25519 " + "A" * 68, BACKEND_DEPLOY_KEY="synthetic",
                        GITHUB_ACTOR="synthetic", GH_TOKEN="synthetic")
        self.status = dict(target=self.req["target"], revision="c" * 40, image=review["image_ref"])
        self.env["BACKEND_STATE"] = deploy.pf.predecessor_hash(self.status)
        self.data = {
            "branches/main": {"protected": True, "commit": {"sha": self.env["GITHUB_SHA"]}},
            "environments/backend-production": dict(name="backend-production", id=1,
                deployment_branch_policy=dict(protected_branches=False, custom_branch_policies=True)),
            "environments/backend-production/deployment-branch-policies": dict(
                total_count=1, branch_policies=[dict(type="branch", name="main")]),
        }
        self.enterContext(patch.object(deploy, "api", side_effect=self.data.__getitem__))
        self.execute = self.enterContext(patch.object(deploy, "execute", return_value=self.env["GITHUB_SHA"].encode()))
        self.publication = self.enterContext(patch.object(deploy, "publication",
                                                          return_value=base64.b64decode(self.req["receipt"])))

    def test_push_is_rollout_only_from_current_protected_main(self):
        deploy.authenticate(self.env)
        for action in ("bootstrap", "rollout"):
            deploy.authenticate(dict(self.env, GITHUB_EVENT_NAME="workflow_dispatch", BACKEND_ACTION=action))
        for change in (dict(BACKEND_ACTION="bootstrap"), dict(BACKEND_ACTION="rollback"),
                       dict(GITHUB_EVENT_NAME="workflow_dispatch", BACKEND_ACTION="rollback"),
                       dict(GITHUB_RUN_ATTEMPT="2"), dict(GITHUB_EVENT_NAME="pull_request"),
                       dict(GITHUB_SHA="d" * 40), dict(GITHUB_WORKFLOW_REF="other")):
            with self.assertRaises(Refusal):
                deploy.authenticate(dict(self.env, **change))
        for path, replacement in [
            ("branches/main", {"protected": False}),
            ("environments/backend-production/deployment-branch-policies", {"total_count": 2}),
        ]:
            with patch.dict(self.data, {path: replacement}), self.assertRaises(Refusal):
                deploy.authenticate(self.env)

    def test_compares_installed_revision_not_just_the_last_push(self):
        self.assertEqual(deploy.plan(self.env, self.status)["needed"], "false")
        self.assertEqual([call.args[4] for call in self.execute.call_args_list],
                         [rev * 40 for rev in ("c", "a")])
        for call in self.execute.call_args_list:
            for path in ("services/backend/LICENSE", "services/backend/image-notices.sh",
                         "client/admin/src", "client/admin/index.html", "client/admin/vite.config.ts",
                         "client/scripts/ui-boundary.mjs", "client/package-lock.json"):
                self.assertIn(path, call.args)
            for path in ("client/app/", "client/packages/ui/", "design/brand/"):
                self.assertFalse(any(arg.startswith(path) for arg in call.args))
        self.execute.side_effect = [b"installed tree", b"new tree"]
        self.assertEqual(deploy.plan(self.env, self.status)["needed"], "true")
        self.assertEqual(deploy.plan(dict(self.env, BACKEND_ACTION="bootstrap"),
                                     {"target": self.status["target"]})["needed"], "true")

    def test_paused_service_cannot_trigger_an_image_build(self):
        self.assertEqual(deploy.plan(self.env, dict(self.status, paused=True))["needed"], "false")
        self.execute.assert_not_called()

    def test_same_run_evidence_and_selected_store_are_required_before_writing(self):
        self.execute.side_effect = [base64.b64decode(self.req["manifest"]), self.env["GITHUB_SHA"].encode()]
        with patch.object(deploy, "send") as send:
            deploy.deploy(self.env, self.status)
            self.publication.assert_called_once_with("42")
            sent = send.call_args.args[0]
            self.assertEqual(sent["review"], self.req["review"])
            self.assertEqual(sent["expected"], self.status)
            self.assertEqual(sent["action"], "rollout")
            for changes in (dict(BACKEND_STATE="changed"), dict(BACKEND_RECEIPT_SHA256=digest("f"))):
                with self.assertRaises(Refusal):
                    deploy.deploy(dict(self.env, **changes), self.status)
            send.assert_called_once()

    def test_posthog_token_is_only_delivered_when_enabled(self):
        for enabled, action, expected in [("", "rollout", None), ("true", "rollout", PROJECT_TOKEN),
                                          ("true", "bootstrap", PROJECT_TOKEN)]:
            env = dict(self.env, GITHUB_EVENT_NAME="workflow_dispatch", BACKEND_ACTION=action,
                       BACKEND_POSTHOG_ENABLED=enabled, SITUATE_POSTHOG_TOKEN=PROJECT_TOKEN)
            self.execute.side_effect = [base64.b64decode(self.req["manifest"]), self.env["GITHUB_SHA"].encode()]
            with patch.object(deploy, "send") as send:
                deploy.deploy(env, self.status)
                request = send.call_args.args[0]
                self.assertEqual(request.pop("posthog_token"), expected)
                self.assertNotIn(PROJECT_TOKEN, json.dumps(request))

    def test_enabled_posthog_refuses_missing_or_private_tokens_before_delivery(self):
        with patch.object(deploy, "send") as send:
            for token in ("", "phx_" + "a" * 24, "phc_short", PROJECT_TOKEN + "\n"):
                env = dict(self.env, BACKEND_POSTHOG_ENABLED="true", SITUATE_POSTHOG_TOKEN=token)
                with self.assertRaisesRegex(Refusal, "^Expected a public PostHog project token[.]$"):
                    deploy.deploy(env, self.status)
            send.assert_not_called()

    def test_handoff_accepts_a_new_certified_host_but_not_a_new_database(self):
        for field in ("server_id", "host_key_sha256", "database_oid", "volume_id", "ingress_scope_sha256"):
            before = self.status["target"][field]
            with patch.dict(self.status["target"], {field: digest("1") if ":" in before else "1111"}):
                self.execute.return_value = json.dumps(self.status).encode()
                if field in ("server_id", "host_key_sha256"):
                    self.assertEqual(deploy.inspect(self.env), self.status)
                else:
                    with self.assertRaises(Refusal):
                        deploy.inspect(self.env)

    def test_paused_or_running_delivery_requires_an_explicit_ingress_repin(self):
        original = self.env["BACKEND_TARGET"]
        moved = dict(self.status["target"], server_id="5001", host_key_sha256=digest("3"),
                     ingress_scope_sha256=digest("4"))
        for paused in (False, True):
            status = dict(self.status, target=moved, paused=paused)
            self.execute.return_value = json.dumps(status).encode()
            with self.assertRaisesRegex(Refusal, "store or route"):
                deploy.inspect(self.env)
            self.assertEqual(self.env["BACKEND_TARGET"], original)
            pinned = dict(self.env, BACKEND_TARGET=json.dumps(moved))
            self.assertEqual(deploy.inspect(pinned), status)
            with self.assertRaisesRegex(Refusal, "selection"):
                deploy.deploy(pinned, status)
        self.publication.assert_not_called()

    def test_bad_ssh_ca_never_contacts_target(self):
        with self.assertRaises(Refusal):
            deploy.send(self.req, "ssh-ed25519 invalid", "unused")
        self.execute.assert_not_called()
