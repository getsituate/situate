import importlib.util
import io
import json
from contextlib import redirect_stderr, redirect_stdout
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

    def test_rehearsal_covers_both_backend_origins_without_admitting_traffic(self):
        with tempfile.TemporaryDirectory() as work:
            root, ca, _ = rehearsal.fixtures(Path(work), Mock())
            tls = root / 'tls/caddy/certificates/acme-v02.api.letsencrypt.org-directory'
            admin = f'admin.{rehearsal.APEX}'
            sync = f'sync.{rehearsal.APEX}'
            self.assertTrue((tls / admin / f'{admin}.json').is_file())
            host = Mock()
            expected = {(sync, '/readyz'): b'404', (sync, '/v1/sync/events'): b'503', (sync, '/'): b'404',
                        (admin, '/'): b'503', (admin, '/readyz'): b'404', (admin, '/v1/sync/events'): b'404'}
            host.probe.side_effect = lambda _, name, path, options: Mock(stdout=expected[name, path])
            with patch.object(rehearsal, 'ROOT', Path(work)):
                routes = Path(work) / 'infrastructure/backend/host/sync.caddy'
                routes.parent.mkdir(parents=True)
                routes.write_text(f'https://{sync} {{}}')
                rehearsal.check_backend_routes(host, ca)
                self.assertEqual({call.args[1] for call in host.probe.call_args_list}, {sync})
                host.reset_mock()
                routes.write_text(f'https://{sync} {{}}\nhttps://{admin} {{}}')
                rehearsal.check_backend_routes(host, ca)
                self.assertEqual({call.args[1:3] for call in host.probe.call_args_list}, set(expected))
                expected[admin, '/v1/sync/events'] = b'503'
                with self.assertRaisesRegex(rehearsal.RehearsalError, 'Unexpected admin route'):
                    rehearsal.check_backend_routes(host, ca)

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

    def test_pending_builder_blocks_cleanup_and_never_issues_a_receipt(self):
        for pending in (42, 43):
            with self.subTest(pending=pending), tempfile.TemporaryDirectory() as work:
                cloud = rehearsal.Cloud('unused', 'sit-prod-42-1')
                receipt = Path(work) / 'qualification.json'
                output = io.StringIO()
                writes = []

                def api(method, path, *args, **kwargs):
                    if method == 'GET':
                        action = int(path.split('/')[1])
                        return {'action': {'id': action, 'status': 'running' if action == pending else 'success'}}
                    writes.append((method, path))
                    return {'server': {'id': 7}, 'action': {'id': 42}, 'next_actions': [{'id': 43}]}

                def inventory(kind):
                    if kind == 'servers':
                        return [{'id': 7, 'name': f'{cloud.scope}-builder', 'labels': {'rehearsal': cloud.scope}}]
                    return []

                def exercise(client, *_):
                    rehearsal.make_server(client, 'builder', 1, 2, 'private fixture')

                with patch.object(cloud, 'preflight'), patch.object(cloud, 'list', side_effect=inventory), \
                        patch.object(cloud, 'call', side_effect=api), patch.object(rehearsal.time, 'sleep'), \
                        patch.object(rehearsal, 'exercise', side_effect=exercise), redirect_stderr(output), \
                        self.assertRaisesRegex(rehearsal.RehearsalError, f'action {pending} did not settle'):
                    rehearsal.qualify(cloud, 'a' * 40, receipt)
                self.assertEqual(writes, [('POST', 'servers')])
                self.assertFalse(receipt.exists())
                self.assertIn('pending action 43', output.getvalue())
                self.assertEqual('pending action 42' in output.getvalue(), pending == 42)
                self.assertNotIn('private fixture', output.getvalue())

    def test_uncertain_delete_stops_cleanup_before_removing_the_firewall(self):
        cloud = rehearsal.Cloud('unused', 'sit-prod-42-1')

        def inventory(kind):
            if kind not in ('servers', 'firewalls'):
                return []
            return [{'id': 7, 'name': f'{cloud.scope}-builder', 'labels': {'rehearsal': cloud.scope}}]

        with patch.object(cloud, 'list', side_effect=inventory), patch.object(
                cloud, 'call', side_effect=[{'action': {'id': 42}}, OSError('lost connection')]) as call, \
                self.assertRaisesRegex(rehearsal.RehearsalError, 'pending action 42'):
            cloud.cleanup()
        self.assertEqual([request.args[:2] for request in call.call_args_list],
                         [('DELETE', 'servers/7'), ('GET', 'actions/42')])

    def test_lost_create_response_prevents_mutation_even_without_an_action_id(self):
        cloud = rehearsal.Cloud('unused', 'sit-prod-42-1')
        with patch.object(cloud, 'call', side_effect=OSError('lost connection')) as call:
            with self.assertRaises(OSError):
                cloud.create('servers', {})
            with self.assertRaisesRegex(rehearsal.RehearsalError, 'unconfirmed POST servers'):
                cloud.cleanup()
            with self.assertRaises(rehearsal.RehearsalError):
                cloud.create('servers', {})
            call.assert_called_once()

    def test_delayed_create_and_start_finish_before_the_next_mutation(self):
        cloud = rehearsal.Cloud('unused', 'sit-prod-42-1')
        replies = [{'server': {'id': 7}, 'action': {'id': 42}, 'next_actions': [{'id': 43}]},
                   {'action': {'id': 42, 'status': 'running'}},
                   {'action': {'id': 42, 'status': 'success'}},
                   {'action': {'id': 43, 'status': 'success'}},
                   {'action': {'id': 44}}, {'action': {'id': 44, 'status': 'success'}}]
        with patch.object(cloud, 'call', side_effect=replies) as call, patch.object(rehearsal.time, 'sleep'):
            self.assertEqual(cloud.create('servers', {}), {'id': 7})
            cloud.action('servers', 7, 'shutdown')
            cloud.require_settled()
        self.assertEqual([request.args[:2] for request in call.call_args_list], [
            ('POST', 'servers'), ('GET', 'actions/42'), ('GET', 'actions/42'), ('GET', 'actions/43'),
            ('POST', 'servers/7/actions/shutdown'), ('GET', 'actions/44')])

    def test_only_the_expected_final_action_status_permits_cleanup(self):
        for response in (None, {'id': 42, 'status': 'unknown'}, {'id': 41, 'status': 'success'}):
            cloud = rehearsal.Cloud('unused', 'sit-prod-42-1')
            with self.subTest(response=response), patch.object(
                    cloud, 'call', side_effect=[{'action': {'id': 42}}, {'action': response}]) as call:
                with self.assertRaises(rehearsal.RehearsalError):
                    cloud.action('volumes', 7, 'detach')
                with self.assertRaisesRegex(rehearsal.RehearsalError, 'pending action 42'):
                    cloud.cleanup()
                self.assertEqual(call.call_count, 2)

    def test_action_failure_reports_only_the_id_command_and_error_code(self):
        cloud = rehearsal.Cloud('unused', 'sit-prod-42-1')
        data = {'id': 42, 'status': 'error', 'command': 'create_server',
                'error': {'code': 'resource_unavailable', 'message': 'private provider data'}}
        with patch.object(cloud, 'call', side_effect=[{'action': {'id': 42}}, {'action': data}]) as call:
            with self.assertRaisesRegex(rehearsal.RehearsalError,
                                        r'^Hetzner action 42 \(create_server\) failed: resource_unavailable\.$'):
                cloud.create('servers', {})
            call.assert_called_with('GET', 'actions/42')
            cloud.require_settled()

    def test_reporting_cleanup_failure_preserves_an_earlier_rehearsal_error(self):
        cloud = rehearsal.Cloud('unused', 'sit-prod-42-1')
        output = io.StringIO()
        with patch.object(cloud, 'preflight'), patch.object(
                cloud, 'cleanup', side_effect=rehearsal.RehearsalError('cleanup failed')), patch.object(
                rehearsal, 'exercise', side_effect=rehearsal.RehearsalError('provisioning failed')):
            with redirect_stderr(output), self.assertRaisesRegex(rehearsal.RehearsalError, 'provisioning failed'):
                rehearsal.qualify(cloud, 'a' * 40, Mock())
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

        def inventory(kind):
            return [entry for entry in resources.get(kind, [])
                    if entry['labels'].get('rehearsal') == scope]

        def drop(kind, rid):
            removed.append((kind, rid))
            resources[kind] = [entry for entry in resources[kind] if entry['id'] != rid]

        cloud = rehearsal.Cloud('unused', scope)
        with patch.object(cloud, 'list', side_effect=inventory), patch.object(cloud, 'drop', side_effect=drop):
            cloud.cleanup(keep_image=4)
        self.assertEqual(removed, [('servers', 2)])
        self.assertEqual([entry['id'] for entry in resources['images']], [3, 4])

    def firewall_fixture(self):
        cloud = rehearsal.Cloud('unused', 'sit-prod-42-1')
        firewall = {'id': 7, 'name': f'{cloud.scope}-runtime',
                    'labels': {'rehearsal': cloud.scope}, 'applied_to': []}
        return cloud, firewall

    def test_cleanup_waits_for_firewall_release_and_verifies_disappearance(self):
        cloud, fw = self.firewall_fixture()
        attached = {**fw, 'applied_to': [{'type': 'server', 'server': {'id': 42}}]}
        rows = iter([[attached], [fw], [], []])
        with patch.object(cloud, 'list', side_effect=lambda k: next(rows) if k == 'firewalls' else []), \
                patch.object(cloud, 'call', side_effect=[{'firewall': attached}, {'firewall': fw}, {}]) as call, \
                patch.object(rehearsal.time, 'sleep') as sleep:
            cloud.cleanup()
        self.assertEqual([request.args[:2] for request in call.call_args_list],
                         [('GET', 'firewalls/7'), ('GET', 'firewalls/7'), ('DELETE', 'firewalls/7')])
        self.assertEqual(sleep.call_count, 2)

    def test_deleted_servers_can_remain_on_the_firewall_for_several_minutes(self):
        cloud, fw = self.firewall_fixture()
        attached = [{'type': 'server', 'server': {'id': sid}} for sid in (41, 42)]
        elapsed = 0

        def advance(seconds):
            nonlocal elapsed
            elapsed += seconds

        def observe(method, path, **kwargs):
            self.assertEqual((method, path), ('GET', 'firewalls/7'))
            return {'firewall': {**fw, 'applied_to': attached if elapsed < 200 else []}}

        with patch.object(rehearsal.time, 'sleep', side_effect=advance), \
                patch.object(cloud, 'call', side_effect=observe) as reads, \
                patch.object(cloud, 'list', return_value=[]), patch.object(cloud, 'drop') as drop:
            cloud.drop_firewall(fw)
        self.assertGreaterEqual(elapsed, 200)
        self.assertLessEqual(reads.call_count, 21)
        drop.assert_called_once_with('firewalls', 7)

    def test_busy_firewall_rechecks_identity_before_another_delete(self):
        for status, code in ((400, 'resource_in_use'), (409, 'conflict'), (423, 'locked')):
            cloud, fw = self.firewall_fixture()
            path = 'https://api.hetzner.cloud/v1/firewalls/7'
            rejection = rehearsal.urllib.error.HTTPError(path, status, 'busy', {},
                io.BytesIO(json.dumps({'error': {'code': code}}).encode()))
            current = json.dumps({'firewall': fw}).encode()
            rows = iter([[fw], [], []])
            with self.subTest(code=code), patch.object(rehearsal.time, 'sleep'), \
                    patch.object(cloud, 'list', side_effect=lambda k: next(rows) if k == 'firewalls' else []), \
                    patch.object(cloud.opener, 'open', side_effect=[
                        io.BytesIO(current), rejection, io.BytesIO(current), io.BytesIO(b'')]) as request:
                cloud.cleanup()
            self.assertEqual([(c.args[0].method, c.args[0].full_url) for c in request.call_args_list],
                             [('GET', path), ('DELETE', path)] * 2)

    def test_firewall_cleanup_refuses_drift_and_persistent_attachments(self):
        cloud, fw = self.firewall_fixture()
        for change in ({'labels': {}}, {'id': 8}, {'name': 'other'}, {'applied_to': None},
                       {'applied_to': [{'type': 'server', 'server': {'id': 42}}]}):
            with self.subTest(change=change), patch.object(rehearsal.time, 'sleep'), \
                    patch.object(cloud, 'list', side_effect=lambda k: [fw] if k == 'firewalls' else []), \
                    patch.object(cloud, 'call', return_value={'firewall': {**fw, **change}}) as call, \
                    self.assertRaisesRegex(rehearsal.RehearsalError, '[Ff]irewall'):
                cloud.cleanup()
            self.assertTrue(call.called)
            self.assertTrue(all(c.args[0] == 'GET' for c in call.call_args_list))
            self.assertLessEqual(call.call_count, 31)

    def test_unconfirmed_firewall_delete_is_never_replayed(self):
        cloud, fw = self.firewall_fixture()
        with patch.object(cloud, 'list', side_effect=lambda k: [fw] if k == 'firewalls' else []), \
                patch.object(cloud, 'call', side_effect=[{'firewall': fw}, TimeoutError()]) as call, \
                self.assertRaisesRegex(rehearsal.RehearsalError, 'unconfirmed DELETE firewalls/7'):
            cloud.cleanup()
        self.assertEqual([c.args[0] for c in call.call_args_list], ['GET', 'DELETE'])

    def test_firewall_stops_if_ownership_changes_after_a_conflict(self):
        cloud, fw = self.firewall_fixture()
        changed = {**fw, 'labels': {'rehearsal': 'sit-prod-43-1'}}
        responses = [{'firewall': fw}, rehearsal.FirewallBusy('conflict'), {'firewall': changed}]
        with patch.object(cloud, 'list', side_effect=lambda k: [fw] if k == 'firewalls' else []), \
                patch.object(cloud, 'call', side_effect=responses) as call, patch.object(rehearsal.time, 'sleep'), \
                self.assertRaisesRegex(rehearsal.RehearsalError, 'Cannot verify qualification firewall'):
            cloud.cleanup()
        self.assertEqual([c.args[0] for c in call.call_args_list], ['GET', 'DELETE', 'GET'])

    def test_ambiguous_firewall_response_stops_without_a_receipt_or_sensitive_details(self):
        cloud, fw = self.firewall_fixture()
        response = rehearsal.urllib.error.HTTPError('https://api.hetzner.cloud/v1/firewalls/7', 503, 'unavailable', {},
            io.BytesIO(b'{"error":{"code":"resource_in_use","message":"private fixture"}}'))
        with tempfile.TemporaryDirectory() as work, patch.object(cloud, 'preflight'), \
                patch.object(rehearsal, 'exercise', return_value=42), \
                patch.object(cloud, 'list', side_effect=lambda k: [fw] if k == 'firewalls' else []), \
                patch.object(cloud.opener, 'open', side_effect=[
                    io.BytesIO(json.dumps({'firewall': fw}).encode()), response]) as request:
            receipt = Path(work) / 'qualification.json'
            with self.assertRaisesRegex(rehearsal.RehearsalError, 'HTTP 503') as error:
                rehearsal.qualify(cloud, 'a' * 40, receipt)
            self.assertNotIn('private fixture', str(error.exception))
            self.assertFalse(receipt.exists())
            self.assertEqual(request.call_count, 2)

    def test_firewall_creation_waits_for_rule_actions(self):
        cloud, fw = self.firewall_fixture()
        responses = [{'firewall': fw, 'actions': [{'id': 42}]}, {'action': {'id': 42, 'status': 'success'}}]
        with patch.object(cloud, 'call', side_effect=responses) as call:
            self.assertEqual(cloud.create('firewalls', {}), fw)
            call.assert_called_with('GET', 'actions/42')

    def test_inventory_is_always_scoped_to_the_production_run(self):
        cloud = rehearsal.Cloud('unused', 'sit-prod-42-1')
        with patch.object(cloud, 'call', return_value={'servers': []}) as call:
            self.assertEqual(cloud.list('servers'), [])
            call.assert_called_once_with('GET', 'servers?per_page=50&label_selector=rehearsal%3Dsit-prod-42-1')

    def test_qualification_requires_main_and_an_explicit_receipt(self):
        env = {'GITHUB_REPOSITORY': 'getsituate/situate', 'GITHUB_REF': 'refs/heads/main',
               'GITHUB_EVENT_NAME': 'workflow_dispatch', 'GITHUB_RUN_ID': '42',
               'GITHUB_RUN_ATTEMPT': '1', 'GITHUB_SHA': 'a' * 40, 'HCLOUD_TOKEN': 'unused'}
        args = ['github-rehearsal.py', 'qualify-production', 'receipt.json']
        with patch.dict(rehearsal.os.environ, env, clear=True), patch.object(
                rehearsal.sys, 'argv', args), patch.object(rehearsal.os, 'umask'), patch.object(
                rehearsal, 'run', return_value=Mock(stdout=b'a' * 40)), patch.object(
                rehearsal, 'Cloud') as cloud, patch.object(rehearsal, 'qualify') as qualify:
            rehearsal.main()
            cloud.assert_called_once_with('unused', 'sit-prod-42-1')
            qualify.assert_called_once_with(cloud.return_value, 'a' * 40, Path('receipt.json'))
            cloud.reset_mock()
            for argv, ref in [(args[:1], 'refs/heads/main'), (args, 'refs/heads/other')]:
                with patch.object(rehearsal.sys, 'argv', argv), patch.dict(
                        rehearsal.os.environ, {'GITHUB_REF': ref}), self.assertRaises(rehearsal.RehearsalError):
                    rehearsal.main()
            cloud.assert_not_called()

    def test_failed_exercise_does_not_write_a_receipt_or_keep_an_image(self):
        cloud = rehearsal.Cloud('unused', 'sit-prod-42-1')
        with tempfile.TemporaryDirectory() as directory:
            receipt = Path(directory) / 'qualification.json'
            with patch.object(cloud, 'preflight') as preflight, patch.object(cloud, 'cleanup') as cleanup, patch.object(
                    rehearsal, 'exercise', side_effect=rehearsal.RehearsalError('failed')):
                with self.assertRaises(rehearsal.RehearsalError):
                    rehearsal.qualify(cloud, 'a' * 40, receipt)
            preflight.assert_called_once_with()
            cleanup.assert_called_once_with(keep_image=None)
            self.assertFalse(receipt.exists())
