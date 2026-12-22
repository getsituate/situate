import importlib.util
import io
from contextlib import redirect_stderr, redirect_stdout
from email.message import Message
from urllib.error import HTTPError
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

spec = importlib.util.spec_from_file_location('github_rehearsal', Path(__file__).with_name('github-rehearsal.py'))
rehearsal = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rehearsal)


enrollment_spec = importlib.util.spec_from_file_location('host_enrollment', Path(__file__).with_name('host-enrollment.py'))
enrollment = importlib.util.module_from_spec(enrollment_spec)
enrollment_spec.loader.exec_module(enrollment)


class QualificationTest(unittest.TestCase):
    def test_metadata_uses_fixed_link_local_endpoint_and_validates_id(self):
        opener = Mock()
        response = opener.open.return_value = io.BytesIO(b'42\n')
        with patch.object(enrollment.urllib.request, 'build_opener', return_value=opener) as build:
            self.assertEqual(enrollment.instance_id(), '42')
            proxy, redirects = build.call_args.args
            self.assertEqual(proxy.proxies, {})
            self.assertIsNone(redirects.redirect_request())
            opener.open.assert_called_once_with('http://169.254.169.254/hetzner/v1/metadata/instance-id', timeout=5)
            self.assertTrue(response.closed)
            for body in (b'not-an-id', b'42' + b' ' * 63):
                opener.open.return_value = io.BytesIO(body)
                with self.assertRaisesRegex(ValueError, 'Invalid provider instance ID'):
                    enrollment.instance_id()

    def test_instance_query_does_not_start_enrollment(self):
        output = io.StringIO()
        with patch.object(enrollment, 'main') as serve, patch.object(enrollment, 'instance_id', return_value='42'), \
                redirect_stdout(output):
            enrollment.cli(['--instance-id'])
            self.assertEqual(output.getvalue(), '42\n')
            with self.assertRaises(SystemExit):
                enrollment.cli(['--instance-id', 'other'])
            serve.assert_not_called()
            enrollment.cli([])
            serve.assert_called_once_with()

    def test_enrollment_pins_only_the_verified_key(self):
        host = object.__new__(rehearsal.Host)
        host.id = 42
        host.ip = '192.0.2.10'
        host.pin = Mock()
        host.ssh = Mock()
        node = '/fixture/node'
        with tempfile.TemporaryDirectory() as directory, patch.object(
                rehearsal, 'qualification_node', return_value=node), patch.object(
                rehearsal, 'run', side_effect=[Mock(stdout=b'{}'), Mock(stdout=b'fixture-key\n')]) as run:
            work = Path(directory)
            host.enroll('fixture', work)
            fetch, verify = run.call_args_list
            self.assertEqual(fetch.args[0][-1], 'http://192.0.2.10/.well-known/situate-host-key')
            self.assertEqual(fetch.args[0][0], '/usr/bin/curl')
            self.assertNotIn('data', fetch.kwargs)
            self.assertEqual(verify.args[0][0], node)
            self.assertEqual(verify.args[0][-2:], [str(work / 'claim-42.json'), '42'])
            self.assertEqual(verify.kwargs['data'], b'fixture')
            host.pin.assert_called_once_with('fixture-key')
            host.ssh.assert_called_once()

    def serving_host(self):
        host = object.__new__(rehearsal.Host)
        host.ip = '192.0.2.10'
        host.ssh = Mock()
        receipt = dict.fromkeys(('siteSha256', 'downloadSha256', 'updateSha256'), 'a' * 64)
        return host, receipt

    def test_activation_waits_for_the_pinned_https_listener_without_restarting(self):
        host, receipt = self.serving_host()
        with patch.object(rehearsal.subprocess, 'run', side_effect=[
                Mock(returncode=7), Mock(returncode=0, stdout=b'ok\n200')]) as run, \
                patch.object(rehearsal.time, 'sleep') as sleep:
            rehearsal.activate(host, receipt, 'fixture.crt')
        host.ssh.assert_called_once()
        sleep.assert_called_once()
        first, second = run.call_args_list
        self.assertEqual(first, second)
        args = first.args[0]
        self.assertEqual(args[args.index('--cacert') + 1], 'fixture.crt')
        self.assertEqual(args[args.index('--resolve') + 1], f'{rehearsal.APEX}:443:{host.ip}')
        self.assertEqual(args[-1], f'https://{rehearsal.APEX}/healthz')

    def test_activation_stops_on_persistent_connection_failure(self):
        host, receipt = self.serving_host()
        with patch.object(rehearsal.subprocess, 'run', return_value=Mock(returncode=7)) as run, \
                patch.object(rehearsal.time, 'sleep') as sleep, \
                self.assertRaisesRegex(rehearsal.RehearsalError, 'HTTPS.*exit 7'):
            rehearsal.activate(host, receipt, 'fixture.crt')
        self.assertEqual(run.call_count, 10)
        self.assertEqual(sleep.call_count, 9)
        host.ssh.assert_called_once()

    def test_activation_never_retries_tls_http_or_content_failures(self):
        for code, body in ((60, b''), (22, b''), (0, b'ok\n301'), (0, b'wrong response\n200')):
            host, receipt = self.serving_host()
            with self.subTest(code=code, body=body), patch.object(
                    rehearsal.subprocess, 'run', return_value=Mock(returncode=code, stdout=body)) as run, \
                    patch.object(rehearsal.time, 'sleep') as sleep, \
                    self.assertRaises(rehearsal.RehearsalError):
                rehearsal.activate(host, receipt, 'fixture.crt')
            sleep.assert_not_called()
            run.assert_called_once()
            host.ssh.assert_called_once()

    def test_offline_firewall_allows_only_link_local_metadata_egress(self):
        cloud = Mock(scope='sit-prod-42-1')
        cloud.create.return_value = {'id': 42}
        self.assertEqual(rehearsal.make_firewall(cloud, 'new', '192.0.2.10/32', [22], offline=True), 42)
        rules = cloud.create.call_args.args[1]['rules']
        self.assertEqual([r for r in rules if r['direction'] == 'out'], [
            {'direction': 'out', 'protocol': 'tcp', 'port': '80', 'destination_ips': ['169.254.169.254/32']},
        ])
    def test_action_failure_reports_only_the_id_command_and_error_code(self):
        cloud = rehearsal.Cloud('unused', 'sit-prod-42-1')
        data = {'id': 42, 'status': 'error', 'command': 'create_server',
                'error': {'code': 'resource_unavailable', 'message': 'private provider data'}}
        with patch.object(cloud, 'call', return_value={'action': data}) as call:
            with self.assertRaisesRegex(rehearsal.RehearsalError,
                                        r'^Hetzner action 42 \(create_server\) failed: resource_unavailable\.$'):
                cloud.wait_action({'id': 42})
            call.assert_called_once_with('GET', 'actions/42')

    def test_reporting_cleanup_failure_preserves_an_earlier_rehearsal_error(self):
        cloud = rehearsal.Cloud('unused', 'sit-prod-42-1')
        output = io.StringIO()
        with patch.object(cloud, 'preflight'), patch.object(
                cloud, 'cleanup', side_effect=rehearsal.RehearsalError('cleanup failed')), patch.object(
                rehearsal, 'exercise', side_effect=rehearsal.RehearsalError('provisioning failed')):
            with redirect_stderr(output), self.assertRaisesRegex(rehearsal.RehearsalError, 'provisioning failed'):
                rehearsal.qualify(cloud, 'a' * 40)
        self.assertIn('Rehearsal cleanup not verified for rehearsal=sit-prod-42-1: cleanup failed', output.getvalue())

    def test_production_cleanup_leaves_live_resources_and_the_qualified_image(self):
        scope = 'sit-prod-42-1'
        scoped = {'rehearsal': scope}
        resources = {
            'servers': [{'id': 1, 'name': 'production', 'labels': {}},
                        {'id': 2, 'name': f'{scope}-new', 'labels': scoped}],
            'images': [{'id': 3, 'description': 'previous-image', 'labels': {}},
                       {'id': 4, 'description': f'{scope}-image', 'labels': scoped}],
        }
        removed = []

        def inventory(kind, scoped=False):
            self.assertTrue(scoped)
            return [entry for entry in resources.get(kind, [])
                    if entry['labels'].get('rehearsal') == scope]

        def drop(kind, rid):
            removed.append((kind, rid))
            resources[kind] = [entry for entry in resources[kind] if entry['id'] != rid]

        cloud = rehearsal.Cloud('unused', scope)
        with patch.object(cloud, 'list', side_effect=inventory), patch.object(cloud, 'drop', side_effect=drop):
            cloud.cleanup(production=True, keep_image=4)
        self.assertEqual(removed, [('servers', 2)])
        self.assertEqual([entry['id'] for entry in resources['images']], [3, 4])

    def test_experimental_dispatch_uses_only_the_rehearsal_project(self):
        env = {'GITHUB_REPOSITORY': 'getsituate/situate', 'GITHUB_REF': 'refs/heads/immutable-infrastructure',
               'REHEARSAL_HANDOFF': 'start', 'GITHUB_OUTPUT': '/fixture/output',
               'GITHUB_EVENT_NAME': 'workflow_dispatch', 'GITHUB_RUN_ID': '42', 'GITHUB_RUN_ATTEMPT': '1',
               'GITHUB_SHA': 'a' * 40, 'HCLOUD_REHEARSAL_TOKEN': 'test-token', 'HCLOUD_TOKEN': 'unused'}
        with patch.dict(rehearsal.os.environ, env, clear=True), patch.object(
                rehearsal.sys, 'argv', ['github-rehearsal.py']), patch.object(
                rehearsal, 'run', return_value=Mock(stdout=b'a' * 40)), patch.object(
                rehearsal, 'Cloud', return_value=Mock()) as cloud, patch.object(
                rehearsal, 'execute_checkpoint') as execute_checkpoint:
            rehearsal.main()
            cloud.assert_called_once_with('test-token', 'sit-ci-42-1')
            execute_checkpoint.assert_called_once_with(cloud.return_value, 'a' * 40, 'start')

        for event, args in (('push', []), ('workflow_dispatch', ['qualify-production', 'unused'])):
            with self.subTest(event=event, args=args), patch.dict(
                    rehearsal.os.environ, {**env, 'GITHUB_EVENT_NAME': event}, clear=True), patch.object(
                    rehearsal.sys, 'argv', ['github-rehearsal.py', *args]), patch.object(rehearsal, 'Cloud') as cloud:
                with self.assertRaisesRegex(rehearsal.RehearsalError, 'manual rehearsal dispatch|Unexpected qualification repository or ref'):
                    rehearsal.main()
                cloud.assert_not_called()

    def test_checkpoint_can_only_resume_a_different_isolated_first_attempt(self):
        branch = 'refs/heads/immutable-infrastructure'
        for mode in ('advance', 'finish', 'cleanup'):
            self.assertEqual(rehearsal.checkpoint_scope(branch, mode, '42', '43', '1', False), 'sit-ci-42-1')
            for ref, origin, production in (
                    (branch, '43', False), (branch, 'sit-prod-42-1', False),
                    ('refs/heads/main', '42', False), (branch, '42', True)):
                with self.subTest(mode=mode, ref=ref, origin=origin, production=production):
                    with self.assertRaises(rehearsal.RehearsalError):
                        rehearsal.checkpoint_scope(ref, mode, origin, '43', '1', production)
        with self.assertRaisesRegex(rehearsal.RehearsalError, 'fresh workflow run'):
            rehearsal.checkpoint_scope(branch, 'start', '', '42', '2', False)

    def test_only_a_verified_checkpoint_is_retained_between_workflows(self):
        cloud = Mock()
        revision = 'a' * 40
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / 'output'
            with patch.dict(rehearsal.os.environ, {'GITHUB_OUTPUT': str(output)}), patch.object(
                    rehearsal, 'resume_api_handoff', side_effect=rehearsal.RehearsalError('uncertain')):
                with self.assertRaisesRegex(rehearsal.RehearsalError, 'uncertain'):
                    rehearsal.execute_checkpoint(cloud, revision, 'advance')
            self.assertFalse(output.exists())
            with patch.dict(rehearsal.os.environ, {'GITHUB_OUTPUT': str(output)}), patch.object(
                    rehearsal, 'resume_api_handoff') as resume:
                with self.assertRaises(rehearsal.CheckpointReached):
                    rehearsal.execute_checkpoint(cloud, revision, 'advance')
                self.assertEqual(output.read_text(), 'retained=true\n')
                self.assertEqual(resume.call_args.args[3], 'advance')
                output.unlink()
                rehearsal.execute_checkpoint(cloud, revision, 'finish')
                self.assertFalse(output.exists())

    def test_resume_allows_only_provider_owned_ips_of_the_enrolled_servers(self):
        servers = [{'id': i, 'public_net': {'ipv4': {'id': i * 10 + 4}, 'ipv6': {'id': i * 10 + 6}}}
                   for i in (1, 2)]
        rows = [{'id': server['public_net'][kind]['id'], 'assignee_id': server['id'], 'type': kind,
                 'assignee_type': 'server', 'auto_delete': True}
                for server in servers for kind in ('ipv4', 'ipv6')]
        rehearsal.require_rehearsal_primary_ips(rows, servers)
        for malformed in (rows[:-1], [*rows, rows[0]], [{**rows[0], 'auto_delete': False}, *rows[1:]],
                          [{**rows[0], 'assignee_id': 3}, *rows[1:]]):
            with self.assertRaisesRegex(rehearsal.RehearsalError, 'inventory \\(primary_ips\\)'):
                rehearsal.require_rehearsal_primary_ips(malformed, servers)

    def test_resume_waits_for_each_firewall_action(self):
        cloud = Mock()
        cloud.call.return_value = {'actions': [{'id': 42}, {'id': 43}]}
        rehearsal.allow_rehearsal_runner(cloud, 21, '192.0.2.1/32')
        method, path, body = cloud.call.call_args.args
        self.assertEqual((method, path), ('POST', 'firewalls/21/actions/set_rules'))
        self.assertEqual([rule['source_ips'] for rule in body['rules'] if rule['direction'] == 'in'],
                         [['192.0.2.1/32']] * 3)
        self.assertEqual([wait.args for wait in cloud.wait_action.call_args_list], [({'id': 42},), ({'id': 43},)])

    def test_resume_rejects_foreign_resources_before_opening_the_runner_firewall(self):
        cloud = rehearsal.Cloud('unused', 'sit-ci-42-1')
        with patch.object(cloud, 'list', return_value=[{'name': 'production'}]), patch.object(cloud, 'action') as mutate:
            with self.assertRaisesRegex(rehearsal.RehearsalError, 'Unexpected test project inventory'):
                rehearsal.resume_api_handoff(cloud, Path('/fixture'), 'a' * 40, 'advance')
            mutate.assert_not_called()

    def test_rehearsal_zone_requires_an_authoritative_registry_not_found(self):
        scope = 'sit-ci-42-1'
        zone = f'situate-{scope}.net'
        url = f'https://rdap.verisign.com/net/v1/domain/{zone}'
        opener = Mock()
        with patch.object(rehearsal.urllib.request, 'build_opener', return_value=opener):
            headers = Message()
            headers['Content-Type'] = 'application/rdap+json'
            opener.open.side_effect = HTTPError(url, 404, 'Not found', headers, io.BytesIO())
            self.assertEqual(rehearsal.unregistered_rehearsal_zone(scope), zone)
            opener.open.assert_called_once_with(url, timeout=10)
            for status, content_type in ((404, 'text/html'), (429, 'application/rdap+json')):
                with self.subTest(status=status, content_type=content_type):
                    headers.replace_header('Content-Type', content_type)
                    opener.open.side_effect = HTTPError(url, status, 'Failed', headers, io.BytesIO())
                    with self.assertRaisesRegex(rehearsal.RehearsalError, 'did not confirm'):
                        rehearsal.unregistered_rehearsal_zone(scope)

    def test_isolated_cleanup_deletes_only_the_exact_rehearsal_zone(self):
        scope = 'sit-ci-42-1'
        zone = {'id': 42, 'name': f'situate-{scope}.net', 'labels': {'rehearsal': scope}}
        foreign = {'id': 43, 'name': 'getsituate.com', 'labels': {'rehearsal': scope}}
        zones = [zone, foreign]

        def inventory(kind, scoped=False):
            return zones[:] if kind == 'zones' else []

        def drop(kind, identity):
            if kind == 'zones' and identity == 42:
                zones.remove(zone)

        cloud = rehearsal.Cloud('unused', scope)
        with patch.object(cloud, 'list', side_effect=inventory), patch.object(cloud, 'drop', side_effect=drop) as remove:
            with self.assertRaisesRegex(rehearsal.RehearsalError, 'cleanup is incomplete'):
                cloud.cleanup()
            remove.assert_called_once_with('zones', 42)

    def test_failed_exercise_does_not_write_a_receipt_or_keep_an_image(self):
        cloud = rehearsal.Cloud('unused', 'sit-prod-42-1')
        with tempfile.TemporaryDirectory() as directory:
            receipt = Path(directory) / 'qualification.json'
            with patch.object(cloud, 'preflight') as preflight, patch.object(cloud, 'cleanup') as cleanup, patch.object(
                    rehearsal, 'exercise', side_effect=rehearsal.RehearsalError('failed')):
                with self.assertRaises(rehearsal.RehearsalError):
                    rehearsal.qualify(cloud, 'a' * 40, receipt)
            preflight.assert_called_once_with(production=True)
            cleanup.assert_called_once_with(production=True, keep_image=None)
            self.assertFalse(receipt.exists())
