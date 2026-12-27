import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location('reference', HERE / 'reference.py')
ref = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(ref)


class ReferenceTests(unittest.TestCase):
    def invoke(self, *args, env=None, timeout=10):
        return subprocess.run([sys.executable, str(HERE / 'reference.py'), *args],
                              input='', capture_output=True, text=True, timeout=timeout, env=env)

    def test_schema_offline_and_published_pin(self):
        result = self.invoke('--format', 'json', 'schema')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(result.stderr)
        schema = json.loads(result.stdout)
        import jsonschema
        published = json.loads((HERE / 'schema/clispec-v0.3.json').read_text())
        jsonschema.Draft202012Validator(published).validate(schema)
        self.assertEqual(schema['clispec'], '0.3')
        self.assertEqual(len(schema['commands']), 16)
        names = [command['name'] for command in schema['commands']]
        self.assertIn('compare', names)
        self.assertIn('tick-compare', names)
        self.assertIn('tick-probe-plan', names)
        self.assertIn('tick-probe-parse', names)
        sha = hashlib.sha256((HERE / 'schema/clispec-v0.3.json').read_bytes()).hexdigest()
        self.assertIn(f'candidate  {sha}  schema/v0.3.json', (HERE / 'schema/CHECKSUMS.txt').read_text())

    def test_usage_failure_is_json_stderr_with_exit_two(self):
        for args in [[], ['unknown'], ['launch', '--width', '0'], ['--format', 'yaml', 'schema']]:
            result = self.invoke(*args)
            self.assertEqual(result.returncode, 2)
            self.assertFalse(result.stdout)
            self.assertEqual(json.loads(result.stderr)['error']['kind'], 'reference_failed')

    def test_prepare_copy_hash_and_refuse_retry_without_overwriting(self):
        with tempfile.TemporaryDirectory() as tmp:
            source, target = Path(tmp) / 'source', Path(tmp) / 'private'
            source.mkdir(); (source / 'Warcraft III.exe').write_bytes(b'synthetic PE fixture')
            (source / 'sample.mpq').write_bytes(b'synthetic archive fixture')
            result = self.invoke('prepare', '--source', str(source), '--run-dir', str(target))
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout)['file_count'], 2)
            before = (target / 'source.json').read_bytes()
            result = self.invoke('prepare', '--source', str(source), '--run-dir', str(target))
            self.assertEqual(result.returncode, 2)
            self.assertEqual((target / 'source.json').read_bytes(), before)
            self.assertEqual((target / 'game/sample.mpq').read_bytes(), (source / 'sample.mpq').read_bytes())

    def test_mark_same_dedup_key_twice_converges_to_one_row(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            first = ref.mark(root, 'campaign-wait', {'step_act': 'wait'}, dedup_key=3)
            again = ref.mark(root, 'campaign-wait', {'step_act': 'wait'}, dedup_key=3)
            other = ref.mark(root, 'campaign-wait', {'step_act': 'wait'}, dedup_key=4)
            plain = ref.mark(root, 'launch', {})
            rows = (root / 'actions.ndjson').read_text().splitlines()
            self.assertEqual(len(rows), 3)
            self.assertEqual(first, again)
            self.assertNotEqual(first, other)
            self.assertNotIn('dedup_key', plain)

    def test_prepare_refuses_links_and_nested_destination(self):
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / 'source'; source.mkdir()
            (source / 'Warcraft III.exe').write_bytes(b'synthetic')
            (source / 'link').symlink_to('/etc/passwd')
            result = self.invoke('prepare', '--source', str(source), '--run-dir', str(Path(tmp) / 'private'))
            self.assertEqual(result.returncode, 2)
            self.assertFalse((Path(tmp) / 'private').exists())
            (source / 'link').unlink()
            result = self.invoke('prepare', '--source', str(source), '--run-dir', str(source / 'nested'))
            self.assertEqual(result.returncode, 2)

    def test_process_ownership_refusal_and_missing_container(self):
        completed = subprocess.CompletedProcess([], 0, json.dumps([{'Config': {'Labels': {}}}]).encode(), b'')
        with patch.object(ref.subprocess, 'run', return_value=completed):
            with self.assertRaisesRegex(ref.Failure, 'ownership'): ref.inspect(Path('/private'))
        missing = subprocess.CompletedProcess([], 1, b'', b'error: no such object: example')
        info = subprocess.CompletedProcess([], 0, b'24.0.0', b'')
        with patch.object(ref.subprocess, 'run', side_effect=[missing, info]) as run:
            self.assertIsNone(ref.inspect(Path('/private')))
            self.assertEqual(run.call_args_list[1].args[0][:2], ['docker', 'info'])

    def test_status_refuses_inspect_output_over_protocol_bytes(self):
        schema = json.loads((HERE / 'schema.json').read_text())
        self.assertEqual(schema['clispec'], '0.3')
        self.assertEqual(schema['extensions']['collection_limits']['protocol_bytes'], ref.MAX_METADATA)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            run = root / 'run'
            run.mkdir()
            (run / 'source.json').write_text('{}\n')
            resolved = str(run.resolve())
            bindir = root / 'bin'
            bindir.mkdir()
            docker = bindir / 'docker'
            docker.write_text(
                f'#!{sys.executable}\n'
                'import os, sys\n'
                'from pathlib import Path\n'
                'stream = sys.stderr if os.environ.get("DOCKER_STREAM") == "stderr" else sys.stdout\n'
                'stream.buffer.write(Path(os.environ["DOCKER_INSPECT_OUT"]).read_bytes())\n'
                'sys.exit(int(os.environ.get("DOCKER_EXIT", "0")))\n'
            )
            docker.chmod(0o755)
            oversized = root / 'oversized.json'
            small = root / 'small.json'
            pad = 'p' * (ref.MAX_METADATA + 1)
            document = {'Config': {'Labels': {ref.LABEL: resolved}}, 'State': {'Running': False, 'pad': pad}}
            oversized.write_text(json.dumps([document]))
            self.assertGreater(oversized.stat().st_size, ref.MAX_METADATA)
            small.write_text(json.dumps([{'Config': {'Labels': {ref.LABEL: resolved}}, 'State': {'Running': False}}]))
            env = os.environ.copy()
            env['PATH'] = str(bindir) + os.pathsep + env.get('PATH', '')
            env['DOCKER_INSPECT_OUT'] = str(oversized)
            for stream in ['stdout', 'stderr']:
                for exit_code in ['0', '1']:
                    with self.subTest(stream=stream, exit_code=exit_code):
                        env.update(DOCKER_STREAM=stream, DOCKER_EXIT=exit_code)
                        result = self.invoke('status', '--run-dir', resolved, env=env, timeout=30)
                        self.assertEqual(result.returncode, 2, result.stderr)
                        self.assertFalse(result.stdout)
                        error = json.loads(result.stderr)['error']
                        self.assertEqual(error['kind'], 'reference_failed')
                        self.assertIn('exceeds 2 MiB', error['message'])
                        self.assertFalse(error['retryable'])
                        self.assertNotIn(pad[:64], result.stdout)
                        self.assertNotIn(pad[:64], result.stderr)
            env.update(DOCKER_STREAM='stdout', DOCKER_EXIT='0')
            env['DOCKER_INSPECT_OUT'] = str(small)
            result = self.invoke('status', '--run-dir', resolved, env=env, timeout=30)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertFalse(result.stderr)
            self.assertEqual(json.loads(result.stdout)['state'], {'Running': False})

    def test_command_bound_and_failure(self):
        for completed in [subprocess.CompletedProcess([], 0, b'x' * (ref.MAX_METADATA + 1), b''),
                          subprocess.CompletedProcess([], 3, b'', b'failure')]:
            with patch.object(ref.subprocess, 'run', return_value=completed):
                with self.assertRaises(ref.Failure): ref.command(['synthetic'])

    def test_launch_is_isolated_and_safe_to_repeat_while_running(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp); (path / 'source.json').write_text('{}')
            args = argparse.Namespace(run_dir=tmp, width=640, height=480, dpi=96, game_arg=['-window'])
            with patch.object(ref, 'inspect', return_value=None), patch.object(ref, 'command', side_effect=['sha256:fixture', 'container-fixture']) as call:
                ref.launch(args)
                argv = call.call_args_list[1].args[0]
                self.assertEqual(argv[argv.index('--network') + 1], 'none')
                self.assertIn('--read-only', argv)
                self.assertIn('no-new-privileges', argv)
                self.assertNotIn('--privileged', argv)
                self.assertEqual(argv[-1], '-window')
            state = {'State': {'Running': True}, 'Config': {
                'Env': ['REFERENCE_WIDTH=640', 'REFERENCE_HEIGHT=480', 'REFERENCE_DPI=96'],
                'Cmd': ['sh', '/harness/session.sh', '-window']}}
            with patch.object(ref, 'inspect', return_value=state), patch.object(ref, 'command') as call:
                self.assertTrue(ref.launch(args)['already_running'])
                call.assert_not_called()

    def test_running_launch_refuses_changed_calibration_or_game_arguments(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp); (path / 'source.json').write_text('{}')
            args = argparse.Namespace(run_dir=tmp, width=800, height=600, dpi=96, game_arg=[])
            state = {'State': {'Running': True}, 'Config': {
                'Env': ['REFERENCE_WIDTH=800', 'REFERENCE_HEIGHT=600', 'REFERENCE_DPI=96'],
                'Cmd': ['sh', '/harness/session.sh']}}
            for field, changed in [('width', 1024), ('height', 480), ('dpi', 120), ('game_arg', ['-window'])]:
                original = getattr(args, field)
                setattr(args, field, changed)
                with patch.object(ref, 'inspect', return_value=state), patch.object(ref, 'command') as call:
                    with self.assertRaisesRegex(ref.Failure, 'different'):
                        ref.launch(args)
                    call.assert_not_called()
                setattr(args, field, original)

    def test_failed_launch_receipt_is_not_overwritten_by_retry(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp); (path / 'source.json').write_text('{}')
            prior = b'{"previous":"failed launch attempt"}\n'
            (path / 'launch.json').write_bytes(prior)
            args = argparse.Namespace(run_dir=tmp, width=800, height=600, dpi=96, game_arg=[])
            with patch.object(ref, 'inspect', return_value=None), patch.object(ref, 'command', side_effect=['sha256:fixture', 'container-fixture']) as call:
                with self.assertRaisesRegex(ref.Failure, 'prior launch'):
                    ref.launch(args)
                call.assert_not_called()
            self.assertEqual((path / 'launch.json').read_bytes(), prior)

    def test_report_equal_extent_and_refuse_rescaling(self):
        from PIL import Image
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp); a, b = tmp / 'a.png', tmp / 'b.png'
            Image.new('RGB', (8, 6), 'red').save(a); Image.new('RGB', (8, 6), 'blue').save(b)
            result = self.invoke('report', '--reference', str(a), '--recreation', str(b),
                                 '--output', str(tmp / 'report'), '--note', '<synthetic>')
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn('&lt;synthetic&gt;', (tmp / 'report/index.html').read_text())
            Image.new('RGB', (9, 6)).save(b)
            result = self.invoke('report', '--reference', str(a), '--recreation', str(b),
                                 '--output', str(tmp / 'mismatch'), '--note', 'fixture')
            self.assertEqual(result.returncode, 2)
            self.assertFalse((tmp / 'mismatch').exists())

    def test_report_artifacts_one_pixel_math(self):
        from PIL import Image
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp); a, b = tmp / 'a.png', tmp / 'b.png'
            Image.new('RGB', (1, 1), (10, 20, 30)).save(a)
            Image.new('RGB', (1, 1), (11, 20, 30)).save(b)
            result = self.invoke('report', '--reference', str(a), '--recreation', str(b),
                                 '--output', str(tmp / 'report'), '--note', 'one-pixel')
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(Image.open(tmp / 'report/diff.png').convert('RGB').getpixel((0, 0)), (1, 0, 0))
            self.assertEqual(Image.open(tmp / 'report/mask.png').convert('L').getpixel((0, 0)), 255)
            self.assertEqual(Image.open(tmp / 'report/overlay.png').convert('RGB').getpixel((0, 0)), (10, 20, 30))
            side = Image.open(tmp / 'report/side-by-side.png').convert('RGB')
            self.assertEqual(side.size, (2, 1))
            self.assertEqual([side.getpixel((0, 0)), side.getpixel((1, 0))], [(10, 20, 30), (11, 20, 30)])

    def replay_run(self, tmp, payload=b'synthetic replay fixture', user='tester', docs='Documents'):
        run = Path(tmp) / 'run'
        run.mkdir()
        (run / 'source.json').write_text(json.dumps({'executable_sha256': 'a' * 64}))
        replay = run / 'prefix/drive_c/users' / user / docs / ref.REPLAY_RELATIVE
        replay.parent.mkdir(parents=True)
        replay.write_bytes(payload)
        return run

    def test_export_replay_copies_the_single_candidate_with_a_receipt(self):
        with tempfile.TemporaryDirectory() as tmp:
            run = self.replay_run(tmp)
            args = argparse.Namespace(run_dir=str(run), label='sample-1')
            with patch.object(ref, 'inspect', return_value=None):
                result = ref.export_replay(args)
                self.assertEqual(set(result), {'replay', 'sha256', 'bytes'})
                self.assertEqual((run / 'replays/sample-1.w3g').read_bytes(), b'synthetic replay fixture')
                self.assertEqual(result['bytes'], len(b'synthetic replay fixture'))
                self.assertEqual(result['sha256'], hashlib.sha256(b'synthetic replay fixture').hexdigest())
                receipt = json.loads((run / 'replays/sample-1.json').read_text())
                self.assertEqual(receipt['executable_sha256'], 'a' * 64)
                self.assertEqual(receipt['source'], 'prefix/drive_c/users/tester/Documents/Warcraft III/Replay/LastReplay.w3g')
                with self.assertRaisesRegex(ref.Failure, 'already exists'):
                    ref.export_replay(args)

    def test_export_replay_refuses_ambiguous_linked_oversized_and_running_sources(self):
        with tempfile.TemporaryDirectory() as tmp:
            run = self.replay_run(tmp)
            args = argparse.Namespace(run_dir=str(run), label='sample-2')
            source = run / 'prefix/drive_c/users/tester/Documents' / ref.REPLAY_RELATIVE
            with patch.object(ref, 'inspect', return_value=None):
                other = run / 'prefix/drive_c/users/other/My Documents' / ref.REPLAY_RELATIVE
                other.parent.mkdir(parents=True)
                other.write_bytes(b'second')
                with self.assertRaisesRegex(ref.Failure, 'found 2'):
                    ref.export_replay(args)
                other.unlink()
                source.unlink()
                source.symlink_to('/etc/passwd')
                with self.assertRaisesRegex(ref.Failure, 'not a regular file'):
                    ref.export_replay(args)
                source.unlink()
                source.write_bytes(b'x' * (ref.MAX_REPLAY + 1))
                with self.assertRaisesRegex(ref.Failure, 'exceeds'):
                    ref.export_replay(args)
                self.assertFalse((run / 'replays').exists())
            with patch.object(ref, 'inspect', return_value={'State': {'Running': True}}), \
                    self.assertRaisesRegex(ref.Failure, 'stop the reference run'):
                ref.export_replay(args)

    def test_export_replay_usage_failure_is_json_stderr_with_exit_two(self):
        with tempfile.TemporaryDirectory() as tmp:
            run = self.replay_run(tmp)
            result = self.invoke('export-replay', '--run-dir', str(run), '--label', 'bad label!')
            self.assertEqual(result.returncode, 2)
            self.assertFalse(result.stdout)
            self.assertEqual(json.loads(result.stderr)['error']['kind'], 'reference_failed')

    def test_export_replay_process_writes_only_json_to_stdout(self):
        with tempfile.TemporaryDirectory() as tmp:
            run = self.replay_run(tmp)
            bindir = Path(tmp) / 'bin'
            bindir.mkdir()
            docker = bindir / 'docker'
            docker.write_text(
                f'#!{sys.executable}\n'
                'import sys\n'
                'if sys.argv[1] == "info":\n'
                '    sys.exit(0)\n'
                'sys.stderr.write("Error: No such object: fixture\\n")\n'
                'sys.exit(1)\n'
            )
            docker.chmod(0o755)
            env = os.environ.copy()
            env['PATH'] = str(bindir) + os.pathsep + env.get('PATH', '')
            result = self.invoke('export-replay', '--run-dir', str(run), '--label', 'process-1', env=env)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertFalse(result.stderr)
            output = json.loads(result.stdout)
            self.assertEqual(output['bytes'], len(b'synthetic replay fixture'))
            self.assertEqual((run / 'replays/process-1.w3g').read_bytes(), b'synthetic replay fixture')

    def test_export_replay_schema_matches_its_arguments_and_output(self):
        schema = json.loads((HERE / 'schema.json').read_text())
        command = next(c for c in schema['commands'] if c['name'] == 'export-replay')
        self.assertEqual([a['name'] for a in command['args']], ['--run-dir', '--label'])
        self.assertEqual(sorted(command['stdout_schema']['required']), ['bytes', 'replay', 'sha256'])

    def test_every_command_schema_matches_the_actual_parser(self):
        """The offline schema is the CLI's own introspection; it must not drift.

        `schema` prints what the tool claims to accept. Every command's
        declared arguments, their required-ness and their kind come from the
        same parser that runs the command, so a change to one without the
        other would make the published contract untrue.
        """
        schema = json.loads((HERE / 'schema.json').read_text())
        parser = ref.parser()
        subparsers = next(action for action in parser._actions
                          if isinstance(action, argparse._SubParsersAction))
        declared = {command['name']: command for command in schema['commands']}
        self.assertEqual(list(declared), list(subparsers.choices))
        for name, subparser in subparsers.choices.items():
            command = declared[name]
            options = {option: action for option, action in subparser._option_string_actions.items()
                       if action.dest != 'help'}
            self.assertEqual(sorted(arg['name'] for arg in command['args']), sorted(options), name)
            for arg in command['args']:
                action = options[arg['name']]
                self.assertEqual(arg.get('required', False), action.required, f'{name} {arg["name"]}')
                if isinstance(action, argparse._AppendAction):
                    kind = 'string[]'
                elif isinstance(action, argparse._StoreTrueAction):
                    kind = 'flag'
                elif action.type in (int, ref.positive):
                    kind = 'integer'
                else:
                    kind = 'string'
                self.assertEqual(arg['type'], kind, f'{name} {arg["name"]}')
        globals_declared = schema['global_args']
        format_action = parser._option_string_actions['--format']
        self.assertEqual([arg['name'] for arg in globals_declared], ['--format', '--version'])
        self.assertEqual(globals_declared[0]['enum'], list(format_action.choices))
        self.assertEqual(globals_declared[0]['default'], format_action.default)


class TickCompareTests(unittest.TestCase):
    def invoke(self, *args, timeout=15):
        return subprocess.run(
            [sys.executable, str(HERE / 'reference.py'), *args],
            input='', capture_output=True, text=True, timeout=timeout,
        )

    def _sbs_doc(self, *, identical=True, header_diffs=None, rows=None, first_divergence=None):
        header_diffs = header_diffs or []
        if rows is None:
            rows = [
                {'tick': 0, 'status': 'match', 'left': 'u=2', 'right': 'u=2', 'diffs': []},
                {'tick': 1, 'status': 'match', 'left': 'u=2', 'right': 'u=2', 'diffs': []},
            ]
        matching = sum(1 for r in rows if r['status'] == 'match')
        diverging = len(rows) - matching
        return {
            'schema': 'unit-state',
            'identical': identical,
            'header_diffs': header_diffs,
            'first_divergence': first_divergence,
            'total_ticks': len(rows),
            'compared_ticks': len(rows),
            'matching_ticks': matching,
            'diverging_ticks': diverging,
            'truncated': False,
            'rows': rows,
        }

    def test_side_by_side_json_identical_and_diverging_exit_codes_and_streams(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            ok_path = root / 'ok.json'
            ok_path.write_text(json.dumps(self._sbs_doc()))
            ok_out = root / 'out-ok'
            res = self.invoke('tick-compare', '--side-by-side-json', str(ok_path), '--output', str(ok_out))
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertFalse(res.stderr)
            payload = json.loads(res.stdout)
            self.assertTrue(payload['identical'])
            self.assertFalse(payload['original_client_verified'])
            self.assertIsNone(payload['first_diverging_tick'])
            self.assertEqual((payload['total_ticks'], payload['matching_ticks'], payload['diverging_ticks']), (2, 2, 0))
            self.assertEqual(payload['output_dir'], str(ok_out.resolve()))
            self.assertTrue((ok_out / 'index.html').is_file())
            self.assertTrue((ok_out / 'tick-comparison.json').is_file())

            # Retry against existing output directory refuses with exit 2 and leaves stdout empty.
            retry = self.invoke('tick-compare', '--side-by-side-json', str(ok_path), '--output', str(ok_out))
            self.assertEqual(retry.returncode, 2)
            self.assertFalse(retry.stdout)
            self.assertEqual(json.loads(retry.stderr)['error']['kind'], 'reference_failed')

            # Diverging side-by-side JSON exits 1 with structured JSON on stdout and empty stderr.
            bad_rows = [
                {'tick': 0, 'status': 'match', 'left': 'u=2', 'right': 'u=2', 'diffs': []},
                {
                    'tick': 1,
                    'status': 'diverge',
                    'left': 'u=2',
                    'right': 'u=3',
                    'diffs': [{'field': 'unit_count', 'left': '2', 'right': '3'}],
                },
                {'tick': 2, 'status': 'left_only', 'left': 'u=2', 'right': None, 'diffs': [{'field': 'presence', 'left': 'present', 'right': 'missing'}]},
            ]
            bad_doc = self._sbs_doc(
                identical=False,
                rows=bad_rows,
                first_divergence={'tick': 1, 'field': 'unit_count', 'left': '2', 'right': '3'},
            )
            bad_path = root / 'bad.json'
            bad_path.write_text(json.dumps(bad_doc))
            bad_out = root / 'out-bad'
            res = self.invoke('tick-compare', '--side-by-side-json', str(bad_path), '--only-diffs', '--output', str(bad_out))
            self.assertEqual(res.returncode, 1, res.stderr)
            self.assertFalse(res.stderr)
            payload = json.loads(res.stdout)
            self.assertFalse(payload['identical'])
            self.assertEqual(payload['first_diverging_tick'], 1)
            self.assertEqual((payload['total_ticks'], payload['matching_ticks'], payload['diverging_ticks']), (3, 1, 2))
            self.assertEqual([r['tick'] for r in payload['rows']], [1, 2])
            self.assertFalse(payload['truncated'])

            # --only-diffs must filter BEFORE --max-ticks truncation, and summary covers all rows.
            cap_out = root / 'out-cap'
            res = self.invoke(
                'tick-compare', '--side-by-side-json', str(bad_path),
                '--only-diffs', '--max-ticks', '1', '--output', str(cap_out),
            )
            self.assertEqual(res.returncode, 1, res.stderr)
            self.assertFalse(res.stderr)
            cap = json.loads(res.stdout)
            self.assertEqual([r['tick'] for r in cap['rows']], [1])
            self.assertTrue(cap['truncated'])
            self.assertEqual(cap['divergence_summary']['first_material']['tick'], 1)
            self.assertEqual(cap['divergence_summary']['by_category'].get('presence'), 1)

            # Global --format text produces human-readable summary on stdout.
            txt_out = root / 'out-txt'
            res = self.invoke('--format', 'text', 'tick-compare', '--side-by-side-json', str(bad_path), '--only-diffs', '--output', str(txt_out))
            self.assertEqual(res.returncode, 1, res.stderr)
            self.assertFalse(res.stderr)
            self.assertIn('DIVERGED', res.stdout)
            self.assertIn('first_diverging_tick: 1', res.stdout)

    def test_left_right_manifests_header_diffs_and_max_ticks_truncation(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            left = root / 'left.json'
            right = root / 'right.json'
            left.write_text(json.dumps({
                'schema': 'script-execution',
                'provenance': {'label': 'left-sim'},
                'header': {'map': 'a.w3m', 'version': 1},
                'ticks': [{'tick': i, 'state': {'calls': [f'F{i}']}} for i in range(6)],
            }))
            right.write_text(json.dumps({
                'schema': 'script-execution',
                'provenance': {'label': 'right-sim'},
                'header': {'map': 'a.w3m', 'version': 2},
                'ticks': [{'tick': i, 'state': {'calls': [f'F{i}' if i != 4 else 'G4']}} for i in range(5)],
            }))
            out = root / 'out'
            res = self.invoke(
                'tick-compare', '--left', str(left), '--right', str(right),
                '--max-ticks', '3', '--output', str(out),
            )
            self.assertEqual(res.returncode, 1, res.stderr)
            self.assertFalse(res.stderr)
            payload = json.loads(res.stdout)
            self.assertFalse(payload['identical'])
            self.assertFalse(payload['original_client_verified'])
            self.assertEqual(payload['schema'], 'script-execution')
            self.assertEqual(payload['header_diffs'], [{'field': 'version', 'left': '1', 'right': '2'}])
            self.assertEqual(payload['first_divergence'], {'tick': None, 'field': 'version', 'left': '1', 'right': '2'})
            self.assertEqual(payload['first_diverging_tick'], 4)
            self.assertEqual((payload['total_ticks'], payload['matching_ticks'], payload['diverging_ticks']), (6, 4, 2))
            self.assertTrue(payload['truncated'])
            self.assertEqual(len(payload['rows']), 3)

            # --only-diffs with 2 diffs and --max-ticks 2 must NOT falsely mark truncated=True.
            out_diffs = root / 'out-diffs'
            res = self.invoke(
                'tick-compare', '--left', str(left), '--right', str(right),
                '--max-ticks', '2', '--only-diffs', '--output', str(out_diffs),
            )
            self.assertEqual(res.returncode, 1, res.stderr)
            diffs_payload = json.loads(res.stdout)
            self.assertFalse(diffs_payload['truncated'])
            self.assertEqual([r['tick'] for r in diffs_payload['rows']], [4, 5])

            # Incompatible schema refuses with exit 2.
            bad_right = root / 'bad-right.json'
            bad_right.write_text(json.dumps({'schema': 'unit-state', 'ticks': []}))
            res = self.invoke(
                'tick-compare', '--left', str(left), '--right', str(bad_right),
                '--output', str(root / 'out-schema'),
            )
            self.assertEqual(res.returncode, 2)
            self.assertFalse(res.stdout)
            self.assertFalse((root / 'out-schema').exists())

    def test_max_ticks_and_mode_validation_refuse_with_exit_two(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            sbs = root / 'sbs.json'
            sbs.write_text(json.dumps(self._sbs_doc()))
            for bad_args in [
                ['--output', str(root / 'o1')],
                ['--left', str(sbs), '--output', str(root / 'o2')],
                ['--side-by-side-json', str(sbs), '--left', str(sbs), '--right', str(sbs), '--output', str(root / 'o3')],
                ['--side-by-side-json', str(sbs), '--max-ticks', '0', '--output', str(root / 'o4')],
                ['--side-by-side-json', str(sbs), '--max-ticks', '100001', '--output', str(root / 'o5')],
            ]:
                res = self.invoke('tick-compare', *bad_args)
                self.assertEqual(res.returncode, 2, bad_args)
                self.assertFalse(res.stdout)
                self.assertEqual(json.loads(res.stderr)['error']['kind'], 'reference_failed')

    def test_paired_frames_match_mismatch_clock_and_dimension_refusal(self):
        from PIL import Image
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            sbs = root / 'sbs.json'
            sbs.write_text(json.dumps(self._sbs_doc()))
            ref0, rec0 = root / 'ref0.png', root / 'rec0.png'
            ref1, rec1 = root / 'ref1.png', root / 'rec1.png'
            Image.new('RGB', (4, 3), (10, 20, 30)).save(ref0)
            Image.new('RGB', (4, 3), (10, 20, 30)).save(rec0)
            Image.new('RGB', (4, 3), (10, 20, 30)).save(ref1)
            Image.new('RGB', (4, 3), (11, 20, 30)).save(rec1)
            sha0 = hashlib.sha256(ref0.read_bytes()).hexdigest()
            clock0 = {'epoch': 'e1', 'tick': 0, 'tick_period_ns': 16_000_000, 'animation_ns': 0, 'png_sha256': sha0}

            # Matching frame manifest + matching state -> exit 0.
            frames_ok = root / 'frames-ok.json'
            frames_ok.write_text(json.dumps({
                'version': 1,
                'frames': [{
                    'tick': 0,
                    'reference_png': 'ref0.png',
                    'recreation_png': 'rec0.png',
                    'sim_tick': 0,
                    'reference_frame_clock': clock0,
                    'recreation_frame_clock': clock0,
                }],
            }))
            out_ok = root / 'out-ok'
            res = self.invoke(
                'tick-compare', '--side-by-side-json', str(sbs),
                '--frames', str(frames_ok), '--output', str(out_ok),
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertFalse(res.stderr)
            payload = json.loads(res.stdout)
            self.assertTrue(payload['identical'])
            self.assertEqual((payload['frames_compared'], payload['frames_matching'], payload['frames_differing']), (1, 1, 0))
            self.assertEqual(payload['frames'][0]['frame_alignment']['status'], 'aligned')
            self.assertTrue((out_ok / 'tick-0-side-by-side.png').is_file())
            self.assertTrue((out_ok / 'tick-0-diff.png').is_file())
            self.assertTrue((out_ok / 'tick-0-overlay.png').is_file())

            # Matching state + differing frame -> exit 1 with exact pixel diff count.
            frames_diff = root / 'frames-diff.json'
            frames_diff.write_text(json.dumps({
                'version': 1,
                'frames': [{'tick': 1, 'reference_png': 'ref1.png', 'recreation_png': 'rec1.png'}],
            }))
            out_diff = root / 'out-diff'
            res = self.invoke(
                'tick-compare', '--side-by-side-json', str(sbs),
                '--frames', str(frames_diff), '--output', str(out_diff),
            )
            self.assertEqual(res.returncode, 1, res.stderr)
            self.assertFalse(res.stderr)
            payload = json.loads(res.stdout)
            self.assertFalse(payload['identical'])
            self.assertEqual((payload['frames_compared'], payload['frames_matching'], payload['frames_differing']), (1, 0, 1))
            self.assertEqual(payload['frames'][0]['changed_pixels'], 12)
            self.assertEqual(payload['frames'][0]['max_channel_error'], 1)
            self.assertIn('FRAME DIFF', (out_diff / 'index.html').read_text())

            # Bad frame_clock hash refuses with exit 2 and leaves no partial output dir.
            bad_clock_manifest = root / 'frames-bad-clock.json'
            bad_clock_manifest.write_text(json.dumps({
                'version': 1,
                'frames': [{
                    'tick': 0,
                    'reference_png': 'ref0.png',
                    'recreation_png': 'rec0.png',
                    'reference_frame_clock': {**clock0, 'png_sha256': '0' * 64},
                }],
            }))
            res = self.invoke(
                'tick-compare', '--side-by-side-json', str(sbs),
                '--frames', str(bad_clock_manifest), '--output', str(root / 'out-bad-clock'),
            )
            self.assertEqual(res.returncode, 2)
            self.assertFalse((root / 'out-bad-clock').exists())

            # Mismatched PNG dimensions refuse with exit 2 and leave no partial output dir.
            Image.new('RGB', (5, 3), (10, 20, 30)).save(rec1)
            res = self.invoke(
                'tick-compare', '--side-by-side-json', str(sbs),
                '--frames', str(frames_diff), '--output', str(root / 'out-bad-dim'),
            )
            self.assertEqual(res.returncode, 2)
            self.assertFalse(res.stdout)
            self.assertFalse((root / 'out-bad-dim').exists())

    def test_tick_probe_plan_parse_and_divergence_summary_end_to_end(self):
        import struct
        with tempfile.TemporaryDirectory(dir='/tmp') as tmp:
            root = Path(tmp)
            scenario = {
                'version': 1,
                'nonce': 'unit-check',
                'period_s': 0.25,
                'samples': 2,
                'max_units': 8,
                'include_rng_probe': True,
                'seed': 17,
            }
            scen_path = root / 'scenario.json'
            scen_path.write_text(json.dumps(scenario))
            probe_dir = root / 'probe'
            res = self.invoke('tick-probe-plan', '--scenario', str(scen_path), '--output', str(probe_dir))
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertFalse(res.stderr)
            planned = json.loads(res.stdout)
            self.assertEqual(planned['scope'], 'periodic_jass_tick_snapshot')
            self.assertEqual(planned['entrypoint'], 'PCXTickProbeStart')
            self.assertEqual(planned['output_name'], 'PCX-TICK-unit-check.txt')
            self.assertFalse(planned['deterministic_parity_verified'])
            jass = (probe_dir / 'tick-probe.j').read_text()
            self.assertIn('function PCXTickF32Bits', jass)
            self.assertIn('call SetRandomSeed(17)', jass)
            self.assertIn('call PreloadGenEnd("PCX-TICK-unit-check.txt")', jass)

            # Retry into existing probe directory refuses with exit 2.
            retry = self.invoke('tick-probe-plan', '--scenario', str(scen_path), '--output', str(probe_dir))
            self.assertEqual(retry.returncode, 2)
            self.assertFalse(retry.stdout)

            # Oversized JASS array line budget refuses with exit 2.
            bad_scen = root / 'bad-scenario.json'
            bad_scen.write_text(json.dumps({**scenario, 'samples': 100, 'max_units': 100}))
            bad_res = self.invoke('tick-probe-plan', '--scenario', str(bad_scen), '--output', str(root / 'bad-probe'))
            self.assertEqual(bad_res.returncode, 2)
            self.assertFalse((root / 'bad-probe').exists())

            key = planned['scenario_sha256']
            def f32_i32(val):
                u = struct.unpack('>I', struct.pack('>f', val))[0]
                return u - (1 << 32) if u >= (1 << 31) else u
            hart = int.from_bytes(b'Hart', 'big')
            obs_a = root / 'orig.txt'
            obs_b = root / 'pc3.txt'
            def make_obs(x1, face1):
                return '\n'.join([
                    'function PreloadFiles takes nothing returns nothing',
                    f'\tcall Preload( "PCX_TICK1 {key} begin 2" )',
                    f'\tcall Preload( "PCX_TICK1 {key} T 0 R 111" )',
                    f'\tcall Preload( "PCX_TICK1 {key} U 0 {hart} 0 {f32_i32(-128.5)} {f32_i32(64.0)} {f32_i32(270.0)} {f32_i32(675.0)} {f32_i32(675.0)} {f32_i32(255.0)} {f32_i32(255.0)} 0 0 0" )',
                    f'\tcall Preload( "PCX_TICK1 {key} T 1 R 222" )',
                    f'\tcall Preload( "PCX_TICK1 {key} U 1 {hart} 0 {f32_i32(x1)} {f32_i32(64.0)} {f32_i32(face1)} {f32_i32(675.0)} {f32_i32(675.0)} {f32_i32(255.0)} {f32_i32(255.0)} 851986 0 0" )',
                    f'\tcall Preload( "PCX_TICK1 {key} end 2" )',
                    'endfunction',
                ]) + '\n'
            obs_a.write_text(make_obs(-120.0, 270.0))
            obs_b.write_text(make_obs(-118.5, 265.0))

            man_a = root / 'orig.json'
            man_b = root / 'pc3.json'
            res_a = self.invoke('tick-probe-parse', '--probe', str(probe_dir), '--observation', str(obs_a), '--output', str(man_a), '--label', 'orig')
            self.assertEqual(res_a.returncode, 0, res_a.stderr)
            self.assertEqual(json.loads(res_a.stdout)['samples'], 2)
            res_b = self.invoke('tick-probe-parse', '--probe', str(probe_dir), '--observation', str(obs_b), '--output', str(man_b), '--label', 'pc3')
            self.assertEqual(res_b.returncode, 0, res_b.stderr)

            # Parse into existing output refuses with exit 2.
            dup = self.invoke('tick-probe-parse', '--probe', str(probe_dir), '--observation', str(obs_a), '--output', str(man_a))
            self.assertEqual(dup.returncode, 2)

            # Side-by-side tick-compare detects exact first diverging entity, category, and delta!
            cmp_out = root / 'cmp-out'
            res_cmp = self.invoke('tick-compare', '--left', str(man_a), '--right', str(man_b), '--output', str(cmp_out))
            self.assertEqual(res_cmp.returncode, 1, res_cmp.stderr)
            self.assertFalse(res_cmp.stderr)
            payload = json.loads(res_cmp.stdout)
            self.assertFalse(payload['identical'])
            self.assertEqual(payload['first_diverging_tick'], 1)
            ds = payload['divergence_summary']
            self.assertEqual(ds['first_tick'], 1)
            self.assertEqual(ds['first_entity'], 'Hart@p0[0]')
            self.assertEqual(ds['first_category'], 'facing')
            self.assertEqual(ds['first_field'], 'units[0].face')
            self.assertAlmostEqual(ds['first_delta'], -5.0)
            self.assertEqual(ds['first_material']['field'], 'units[0].face')
            self.assertIn('facing', ds['earliest_by_category'])
            self.assertIn('position', ds['earliest_by_category'])
            self.assertAlmostEqual(ds['earliest_by_category']['position']['delta'], 1.5)
            self.assertGreaterEqual(ds['by_category']['facing'], 1)
            self.assertGreaterEqual(ds['by_category']['position'], 1)
            html_out = (cmp_out / 'index.html').read_text()
            self.assertIn('First Divergence (tick 1)', html_out)
            self.assertIn('Hart@p0[0]', html_out)

    def test_order_family_bucketing_for_harvest_unroot_and_patrol(self):
        with tempfile.TemporaryDirectory(dir='/tmp') as tmp:
            root = Path(tmp)
            def make_unit(raw, owner, order):
                return {'rawcode': raw, 'owner': owner, 'x': 0.0, 'y': 0.0, 'face': 0.0, 'life': 100.0, 'max_life': 100.0, 'mana': 0.0, 'max_mana': 0.0, 'order': order, 'paused': False, 'hidden': False}
            left_doc = {
                'schema': 'wc3-tick-snapshot-v1',
                'provenance': {'label': 'orig'},
                'header': {'seed': 17},
                'ticks': [
                    {'tick': 0, 'state': {'units': [
                        make_unit('hpea', 9, 852018),
                        make_unit('hpea', 9, 852021),
                        make_unit('opeo', 0, 852022),
                        make_unit('etol', 1, 852166),
                        make_unit('hkni', 1, 851991),
                        make_unit('hfoo', 1, 851983),
                    ]}},
                    {'tick': 1, 'state': {'units': [
                        make_unit('hpea', 9, 852018),
                        make_unit('hpea', 9, 852021),
                        make_unit('opeo', 0, 852022),
                        make_unit('etol', 1, 852165),
                        make_unit('hkni', 1, 851991),
                        make_unit('hfoo', 1, 851983),
                    ]}},
                ],
            }
            right_doc = {
                'schema': 'wc3-tick-snapshot-v1',
                'provenance': {'label': 'pc3'},
                'header': {'seed': 17},
                'ticks': [
                    {'tick': 0, 'state': {'units': [
                        make_unit('hpea', 9, 0),
                        make_unit('hpea', 9, 0),
                        make_unit('opeo', 0, 0),
                        make_unit('etol', 1, 0),
                        make_unit('hkni', 1, 851990),
                        make_unit('hfoo', 1, 0),
                    ]}},
                    {'tick': 1, 'state': {'units': [
                        make_unit('hpea', 9, 0),
                        make_unit('hpea', 9, 0),
                        make_unit('opeo', 0, 0),
                        make_unit('etol', 1, 0),
                        make_unit('hkni', 1, 851990),
                        make_unit('hfoo', 1, 851983),
                    ]}},
                ],
            }
            left = root / 'left.json'
            right = root / 'right.json'
            left.write_text(json.dumps(left_doc))
            right.write_text(json.dumps(right_doc))

            out_json = root / 'cmp-json'
            res = self.invoke('tick-compare', '--left', str(left), '--right', str(right), '--output', str(out_json))
            self.assertEqual(res.returncode, 1, res.stderr)
            self.assertFalse(res.stderr)
            ds = json.loads(res.stdout)['divergence_summary']
            self.assertEqual(ds['by_category']['orders'], 11)
            self.assertEqual(ds['by_order_family'], {'harvest': 6, 'other': 1, 'patrol': 2, 'unroot': 2})
            self.assertEqual(ds['earliest_by_order_family']['harvest']['entity'], 'hpea@p9[0]')
            self.assertEqual(ds['earliest_by_order_family']['unroot']['entity'], 'etol@p1[3]')
            self.assertEqual(ds['earliest_by_order_family']['patrol']['entity'], 'hkni@p1[4]')
            self.assertEqual(ds['earliest_by_order_family']['other']['entity'], 'hfoo@p1[5]')
            html_out = (out_json / 'index.html').read_text()
            self.assertIn('order.harvest: 6', html_out)
            self.assertIn('order.unroot: 2', html_out)
            self.assertIn('order.patrol: 2', html_out)

            out_txt = root / 'cmp-txt'
            res_txt = self.invoke('--format', 'text', 'tick-compare', '--left', str(left), '--right', str(right), '--output', str(out_txt))
            self.assertEqual(res_txt.returncode, 1, res_txt.stderr)
            self.assertIn('order_families: harvest=6 other=1 patrol=2 unroot=2', res_txt.stdout)


if __name__ == '__main__':
    unittest.main()
