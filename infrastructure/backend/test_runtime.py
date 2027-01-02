import hashlib
import json
from pathlib import Path
import unittest
from unittest.mock import patch

from host import runtime
from preflight import Refusal


class RuntimeTest(unittest.TestCase):
    def test_checked_out_proxy_and_compose_bytes_match_a_reviewed_scope(self):
        self.assertNotEqual(runtime.SYNC_SCOPE, runtime.ADMIN_SCOPE)
        self.assertIn(runtime.ingress_scope(), (runtime.SYNC_SCOPE, runtime.ADMIN_SCOPE))

    @patch.object(Path, 'is_block_device', return_value=True)
    def test_startup_requires_the_pinned_volume_and_safe_mount(self, device):
        expected = ['8:1', '8:1 ext4 /', str(runtime.ROOT), 'rw,noexec,nodev,nosuid', '0:700']
        with patch.object(runtime, 'run', side_effect=expected) as run:
            runtime.mounted('42')
            self.assertEqual(run.call_args_list[0].args[-1], Path('/dev/disk/by-id/scsi-0HC_Volume_42'))
        for index, value in [(1, '8:2 ext4 /'), (2, str(runtime.ROOT) + '\n/other'),
                             (3, 'rw,nodev,nosuid'), (4, '0:755')]:
            observed = expected.copy()
            observed[index] = value
            with patch.object(runtime, 'run', side_effect=observed), self.assertRaises(Refusal):
                runtime.mounted('42')
        device.return_value = False
        with patch.object(runtime, 'run') as run, self.assertRaises(Refusal):
            runtime.mounted('42')
        run.assert_not_called()

    def test_store_requires_the_existing_writable_bind_mount(self):
        mount = dict(Type='bind', Source=str(runtime.ROOT / 'postgres'),
                     Destination='/var/lib/postgresql/data', RW=True)
        with patch.object(runtime, 'database_info') as read:
            for change in (dict(Type='volume'), dict(Source='/other'), dict(RW=False)):
                with self.assertRaises(Refusal):
                    runtime.store(dict(Id='pg', Mounts=[dict(mount, **change)]))
            read.assert_not_called()
            runtime.store(dict(Id='pg', Mounts=[mount]))
            read.assert_called_once_with('pg', runtime.HERE / 'catalog.sql')

    def test_store_identity_includes_the_observed_catalog(self):
        fingerprint = hashlib.sha256(b'a\nb\n').hexdigest()
        info = dict(pg_system_id='42', database_oid='23', namespace='a' * 64,
                    postgres_version_num=170000, schema=dict(version=1, fingerprint=fingerprint))
        catalog = Path(__file__).resolve().parents[2] / 'services/backend/src/catalog.sql'
        with patch.object(runtime, 'sql', side_effect=[json.dumps(info), 'b\na']):
            self.assertEqual(runtime.database_info('pg', catalog), dict(info, catalog_fingerprint=fingerprint))
        with patch.object(runtime, 'sql', side_effect=[json.dumps(info), 'a']), self.assertRaises(Refusal):
            runtime.database_info('pg', catalog)
