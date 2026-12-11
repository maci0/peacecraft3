"""Contract tests for the asset performance budget tool.

The tool decides whether a change is a performance regression, so its own
decision logic is checked here: what counts as a budget violation, what
`lower` may and may not change, what `compare` calls a regression, and how the
command refuses bad input. Every case is driven by synthetic result documents:
no original assets, no `perf` and no measurement are needed.

    python3 -m unittest discover -s tools/perf -p 'test_*.py'
"""

import contextlib
import importlib.util
import io
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location('perf_assets', HERE / 'assets.py')
assets = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(assets)


def report(workload='demo', **overrides):
    """One measured workload, as `run` writes it."""
    base = {
        'workload': workload,
        'input_digest': 'in' * 16,
        'output_digest': 'out' * 16,
        'work': 100,
        'allocations': 10,
        'reallocations': 5,
        'allocated_bytes': 1000,
        'instructions_user': 1234,
    }
    base.update(overrides)
    return base


def budget(**overrides):
    """One budgeted workload, as `budgets/assets.json` stores it."""
    base = {
        'input_digest': 'in' * 16,
        'output_digest': 'out' * 16,
        'work': 100,
        'allocation_calls': 15,
        'allocated_bytes': 1000,
    }
    base.update(overrides)
    return base


def document(*reports):
    return {'results': list(reports), 'threads': 1,
            'environment': {'rustc': 'rustc 1.99.1', 'perf': 'perf 1',
                            'profile': 'release-o3-thin-lto', 'rustflags': '',
                            'host_target_level': {'target': 'x86_64-unknown-linux-gnu',
                                                  'target_cpu': 'host', 'features': ['sse2']}}}


def capture(function, *args):
    """Run a command handler and return its exit code with what it printed."""
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = function(*args)
    return code, out.getvalue(), err.getvalue()


class BudgetLogicTests(unittest.TestCase):
    def test_a_matching_workload_has_no_violation(self):
        self.assertEqual(assets.violations('demo', budget(), report()), [])

    def test_a_changed_digest_or_work_is_a_violation(self):
        for field, value in (('input_digest', 'other'), ('output_digest', 'other'), ('work', 99)):
            with self.subTest(field=field):
                found = assets.violations('demo', budget(), report(**{field: value}))
                self.assertEqual(len(found), 1, found)
                self.assertIn(field, found[0])

    def test_more_allocations_are_a_violation_and_fewer_are_not(self):
        more = assets.violations('demo', budget(), report(allocations=11))
        self.assertEqual(len(more), 1, more)
        self.assertIn('allocation_calls', more[0])
        self.assertEqual(assets.violations('demo', budget(), report(allocations=1)), [])


class LowerTests(unittest.TestCase):
    def lower(self, budgets, result_document):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'assets.json'
            path.write_text(json.dumps(budgets))
            result = Path(tmp) / 'result.json'
            result.write_text(json.dumps(result_document))
            with patch.object(assets, 'BUDGETS', path):
                code, out, err = capture(assets.command_lower,
                                         type('Args', (), {'result': str(result)})())
            return code, out, err, json.loads(path.read_text())

    def test_lower_refuses_duplicate_workloads_in_one_document(self):
        # Two entries for one workload would let the second lower the
        # budget the first just minted in the same run, undecided.
        doc = {'environment': {'rustc': 'rustc 1.99.1'}, 'results': [report(), report(allocations=1)]}
        code, _, err, stored = self.lower(
            {'version': assets.BUDGET_VERSION, 'workloads': {'demo': budget()}},
            doc,
        )
        self.assertEqual(code, 1)
        self.assertIn('duplicate workload', err)
        self.assertEqual(stored['workloads']['demo']['allocation_calls'], 15)

    def test_lower_refuses_to_raise_a_counter(self):
        code, _, err, stored = self.lower(
            {'version': assets.BUDGET_VERSION, 'workloads': {'demo': budget()}},
            document(report(allocations=11)),
        )
        self.assertEqual(code, 1)
        self.assertIn('would rise', err)
        self.assertEqual(stored['workloads']['demo']['allocation_calls'], 15)

    def test_lower_refuses_a_changed_digest_or_work(self):
        for field, value in (('input_digest', 'other'), ('output_digest', 'other'), ('work', 99)):
            with self.subTest(field=field):
                code, _, err, stored = self.lower(
                    {'version': assets.BUDGET_VERSION, 'workloads': {'demo': budget()}},
                    document(report(**{field: value})),
                )
                self.assertEqual(code, 1)
                self.assertIn(field, err)
                self.assertEqual(stored['workloads']['demo'][field], budget()[field])

    def test_lower_lowers_a_counter_and_records_the_environment(self):
        code, out, _, stored = self.lower(
            {'version': assets.BUDGET_VERSION, 'workloads': {'demo': budget()}},
            document(report(allocations=1, reallocations=0)),
        )
        self.assertEqual(code, 0, out)
        self.assertEqual(stored['workloads']['demo']['allocation_calls'], 1)
        self.assertEqual(stored['rustc'], 'rustc 1.99.1')


class CompareTests(unittest.TestCase):
    def compare(self, before, after, tolerance=2.0):
        with tempfile.TemporaryDirectory() as tmp:
            left = Path(tmp) / 'before.json'
            right = Path(tmp) / 'after.json'
            left.write_text(json.dumps(before))
            right.write_text(json.dumps(after))
            args = type('Args', (), {'before': str(left), 'after': str(right),
                                     'tolerance': tolerance})()
            return capture(assets.command_compare, args)

    def test_an_equal_pair_is_unchanged(self):
        code, _, err = self.compare(document(report()), document(report()))
        self.assertEqual(code, 0, err)
        self.assertEqual(err, '')

    def test_a_changed_output_digest_or_work_is_a_regression(self):
        for field, message in (('output_digest', 'output digest changed'), ('work', 'work')):
            with self.subTest(field=field):
                code, _, err = self.compare(document(report()),
                                            document(report(**{field: 'other' if field == 'output_digest' else 99})))
                self.assertEqual(code, 1)
                self.assertIn(message, err)

    def test_more_allocation_calls_are_a_regression(self):
        code, _, err = self.compare(document(report()), document(report(allocations=11)))
        self.assertEqual(code, 1)
        self.assertIn('allocation calls increased', err)

    def test_more_allocated_bytes_are_a_regression(self):
        code, _, err = self.compare(document(report()),
                                    document(report(allocated_bytes=1001)))
        self.assertEqual(code, 1)
        self.assertIn('allocated bytes increased', err)

    def test_different_inputs_are_not_a_comparison(self):
        code, _, err = self.compare(document(report()),
                                    document(report(input_digest='other')))
        self.assertEqual(code, 1)
        self.assertIn('inputs differ', err)

    def test_grown_instructions_are_a_regression_past_the_tolerance(self):
        code, _, err = self.compare(document(report()),
                                    document(report(instructions_user=2000)))
        self.assertEqual(code, 1)
        self.assertIn('instructions grew', err)

    def test_zero_instruction_counts_decide_nothing(self):
        code, _, err = self.compare(document(report(instructions_user=0)),
                                    document(report(instructions_user=99999)))
        self.assertEqual(code, 1)
        self.assertIn('zero instruction count', err)

    def test_a_different_environment_is_not_a_comparison(self):
        before = document(report())
        after = document(report())
        after['environment']['rustc'] = 'rustc other'
        code, _, err = self.compare(before, after)
        self.assertEqual(code, 1)
        self.assertIn('not a comparison', err)


class CommandLineTests(unittest.TestCase):
    def invoke(self, *args):
        return subprocess.run([sys.executable, str(HERE / 'assets.py'), *args],
                              capture_output=True, text=True, timeout=60, check=False)

    def test_a_missing_or_unknown_command_is_a_usage_error_on_stderr(self):
        for args in ([], ['bogus']):
            with self.subTest(args=args):
                result = self.invoke(*args)
                self.assertEqual(result.returncode, 2)
                self.assertFalse(result.stdout)
                self.assertIn('usage:', result.stderr)


class MispairedRunTests(unittest.TestCase):
    def run_once(self, stdout):
        completed = type('Done', (), {'returncode': 0, 'stdout': stdout, 'stderr': ''})()
        with tempfile.TemporaryDirectory() as tmp:
            with patch.object(assets, 'SCRATCH', Path(tmp)), patch.object(assets, 'RESULTS', Path(tmp) / 'results'), patch.object(assets.subprocess, 'run', return_value=completed):
                return assets.run_once(Path('binary'), 'demo', Path('install'), 1)

    def test_a_report_for_another_workload_is_refused(self):
        wrong = json.dumps(report(workload='other'))
        with self.assertRaisesRegex(RuntimeError, 'mispaired'):
            self.run_once(wrong)

    def test_a_run_with_no_stat_file_is_refused(self):
        with self.assertRaisesRegex(RuntimeError, 'perf wrote no stat'):
            self.run_once(json.dumps(report()))

    def test_duplicate_workloads_are_not_a_check(self):
        document = {'results': [report(), report()]}
        with patch.object(assets, 'load_budgets', return_value={'workloads': {'demo': budget()}}), patch.object(assets, 'measure', return_value=document):
            args = type('Args', (), {'workload': ['demo', 'demo']})()
            code, _, err = capture(assets.command_check, args)
        self.assertEqual(code, 1)
        self.assertIn('duplicate workload', err)


class StaleStatTests(unittest.TestCase):
    def test_run_once_clears_a_stale_stat_before_measuring(self):
        # A prior run's csv under the same name must not survive into the
        # next count: run_once deletes it before perf runs.
        src = Path(assets.__file__).read_text()
        self.assertIn('stat.unlink(missing_ok=True)', src.split('def run_once')[1].split('def run_workload')[0])

    def test_the_median_count_is_ceiled_not_truncated(self):
        # Two runs counting 10 and 11 must not report 10: int(median)
        # truncates 10.5 to 10 and passes a 10-count budget while one
        # run exceeded it. Ceiling never reports less than truncating.
        def fake_run(**overrides):
            base = report()
            base['elapsed_ns_report_only'] = None
            base.update(overrides)
            return base

        runs = iter([fake_run(instructions_user=10), fake_run(instructions_user=11)])
        with patch.object(assets, 'run_once', side_effect=lambda *a: next(runs)):
            measured = assets.run_workload(Path('unused'), 'demo', Path('unused'), 2, 1)
        self.assertEqual(measured['instructions_user'], 11)
        self.assertEqual(measured['instructions_user_min'], 10)
        self.assertEqual(measured['instructions_user_max'], 11)

class InstructionCountTests(unittest.TestCase):
    def test_more_than_one_instructions_line_is_refused(self):
        # One count was asked for; a second line is a mixed file and
        # the first count must not be read as this run's.
        with self.assertRaisesRegex(RuntimeError, 'more than one'):
            assets.instructions_from('289643,,instructions:u,410560,100.00,,\n289644,,instructions:u,410560,100.00,,\n')

    def test_a_counted_window_is_read(self):
        self.assertEqual(assets.instructions_from('289643,,instructions:u,410560,100.00,,\n'), 289643)

    def test_zero_refused_and_multiplexed_counts_are_refused(self):
        for text in ('0,,instructions:u,100,100.00,,\n',
                     '<not counted>,,instructions:u,0,0.00,,\n',
                     '<not supported>,,instructions:u,0,100.00,,\n',
                     '289643,,instructions:u,410560,62.50,,\n',
                     '289643,,instructions:u,410560,nan,,\n',
                     '289643,,instructions:u,410560,inf,,\n',
                     '289643,,instructions:u,410560,??,,\n',
                     '289643,,instructions:u,410560,  ,\n',
                     '289643,,instructions:u,410560\n'):
            with self.subTest(text=text.strip()):
                with self.assertRaises(RuntimeError):
                    assets.instructions_from(text)


class CompareEnvironmentTests(unittest.TestCase):
    def compare_env(self, before_extra, after_extra):
        with tempfile.TemporaryDirectory() as tmp:
            left = Path(tmp) / 'before.json'
            right = Path(tmp) / 'after.json'
            b = document(report()); b.update(before_extra)
            a = document(report()); a.update(after_extra)
            left.write_text(json.dumps(b)); right.write_text(json.dumps(a))
            args = type('Args', (), {'before': str(left), 'after': str(right), 'tolerance': 2.0})()
            return capture(assets.command_compare, args)

    def test_different_rustflags_are_not_a_comparison(self):
        code, _, err = self.compare_env(
            {'environment': {'rustc': 'r', 'perf': 'p', 'profile': 'release-o3-thin-lto', 'rustflags': '-C opt-level=2'}},
            {'environment': {'rustc': 'r', 'perf': 'p', 'profile': 'release-o3-thin-lto', 'rustflags': ''}},
        )
        self.assertEqual(code, 1)
        self.assertIn('rustflags', err)

    def test_different_thread_counts_are_not_a_comparison(self):
        code, _, err = self.compare_env({'threads': 1}, {'threads': 4})
        self.assertEqual(code, 1)
        self.assertIn('threads', err)

    def test_matching_environments_compare_normally(self):
        env = {'environment': {'rustc': 'r', 'perf': 'p', 'profile': 'release-o3-thin-lto', 'rustflags': '',
                               'host_target_level': {'target': 'x86_64-unknown-linux-gnu'}}, 'threads': 1}
        code, _, err = self.compare_env(env, dict(env))
        self.assertEqual(code, 0, err)

    def test_unrecorded_instruction_set_level_is_not_a_comparison(self):
        # Both sides omitting host_target_level (or recording None when the
        # level could not be read) must not compare equal: the lanes the
        # counts ran on are unproven.
        bare = {'environment': {'rustc': 'r', 'perf': 'p', 'profile': 'release-o3-thin-lto', 'rustflags': ''}, 'threads': 1}
        code, _, err = self.compare_env(bare, bare)
        self.assertEqual(code, 1)
        self.assertIn('host_target_level', err)
        nulled = {'environment': {**bare['environment'], 'host_target_level': None}, 'threads': 1}
        code, _, err = self.compare_env(nulled, nulled)
        self.assertEqual(code, 1)
        self.assertIn('host_target_level', err)

    def test_missing_environment_fields_are_not_a_comparison(self):
        code, _, err = self.compare_env({'environment': {'rustc': 'r'}}, {'environment': {'rustc': 'r'}})
        self.assertEqual(code, 1)
        self.assertIn('missing', err)
        self.assertIn('not a comparison', err)

    def test_a_workload_missing_a_verdict_field_is_not_a_comparison(self):
        bare = report()
        del bare['instructions_user']
        code, _, err = self.compare_env({'results': [bare]}, {})
        self.assertEqual(code, 1)
        self.assertIn('instructions_user', err)
        self.assertIn('not a comparison', err)


class MissingFieldTests(unittest.TestCase):
    def test_a_budget_without_a_counter_line_is_ungated(self):
        thin = budget()
        del thin['allocated_bytes']
        found = assets.violations('demo', thin, report(allocated_bytes=10**9))
        self.assertTrue(any('allocated_bytes' in f and 'not in budget' in f for f in found), found)

    def test_lower_refuses_a_report_missing_a_budget_field(self):
        bare = report()
        del bare['allocated_bytes']
        with tempfile.TemporaryDirectory() as tmp:
            budgets_path = Path(tmp) / 'assets.json'
            budgets_path.write_text(json.dumps({'version': assets.BUDGET_VERSION, 'workloads': {'demo': budget()}}))
            result = Path(tmp) / 'result.json'
            result.write_text(json.dumps(document(bare)))
            with patch.object(assets, 'BUDGETS', budgets_path):
                code, _, err = capture(assets.command_lower,
                                       type('Args', (), {'result': str(result)})())
        self.assertEqual(code, 1)
        self.assertIn('allocated_bytes', err)
        self.assertIn('refusing to lower', err)


class RefusalCompletenessTests(unittest.TestCase):
    def test_empty_results_are_not_a_comparison(self):
        with tempfile.TemporaryDirectory() as tmp:
            left = Path(tmp) / 'before.json'; right = Path(tmp) / 'after.json'
            left.write_text(json.dumps(document())); right.write_text(json.dumps(document()))
            args = type('Args', (), {'before': str(left), 'after': str(right), 'tolerance': 2.0})()
            code, _, err = capture(assets.command_compare, args)
        self.assertEqual(code, 1)
        self.assertIn('no workloads', err)

    def test_nonfinite_tolerance_is_not_a_comparison(self):
        with tempfile.TemporaryDirectory() as tmp:
            left = Path(tmp) / 'before.json'; right = Path(tmp) / 'after.json'
            left.write_text(json.dumps(document(report()))); right.write_text(json.dumps(document(report(instructions_user=10**9))))
            args = type('Args', (), {'before': str(left), 'after': str(right), 'tolerance': float('nan')})()
            code, _, err = capture(assets.command_compare, args)
        self.assertEqual(code, 1)
        self.assertIn('tolerance', err)

    def test_lower_without_environment_refuses_without_crash(self):
        with tempfile.TemporaryDirectory() as tmp:
            budgets_path = Path(tmp) / 'assets.json'
            budgets_path.write_text(json.dumps({'version': assets.BUDGET_VERSION, 'workloads': {}}))
            result = Path(tmp) / 'result.json'
            result.write_text(json.dumps({'results': [report('new-work')]}))
            with patch.object(assets, 'BUDGETS', budgets_path):
                code, _, err = capture(assets.command_lower, type('Args', (), {'result': str(result)})())
        self.assertEqual(code, 1)
        self.assertIn('rustc', err)

    def test_external_binary_profile_is_not_release(self):
        # --binary/--no-build runs a binary this runner did not build
        # --release; stamping it release-o3-thin-lto would compare its
        # counts against true release runs as one key.
        fake = {'workload': 'demo', 'input_digest': 'x', 'output_digest': 'y',
                'work': 1, 'allocations': 10, 'reallocations': 0, 'allocated_bytes': 100,
                'instructions_user': 999, 'instructions_user_min': 999,
                'instructions_user_max': 999, 'elapsed_ns_report_only': 1}
        fake_env = {'rustc': 'r', 'perf': 'p', 'profile': 'release-o3-thin-lto',
                    'rustflags': '', 'host_target_level': {'target': 'x'}}
        for overrides in ({'binary': '/somewhere/debug/peacecraft-assets-perf', 'no_build': False},
                          {'binary': None, 'no_build': True}):
            args = type('Args', (), {'install': '/tmp/install', 'workload': ['demo'],
                                     'repeat': 1, 'threads': 1, **overrides})()
            with patch.object(assets, 'resolve_install', lambda a: Path('/tmp/install')), \
                 patch.object(assets, 'run_workload', lambda *a: dict(fake)), \
                 patch.object(assets, 'toolchain', lambda profile='release-o3-thin-lto':
                              {**fake_env, 'profile': profile}):
                doc = assets.measure(args, 'x')
            self.assertEqual(doc['environment']['profile'], 'external-binary-unverified')
        # And `lower` refuses to mint a budget from such a result.
        doc = document(report())
        doc['environment']['profile'] = 'external-binary-unverified'
        code, _, err, _ = LowerTests().lower(
            {'version': assets.BUDGET_VERSION, 'workloads': {'demo': budget()}}, doc)
        self.assertEqual(code, 1)
        self.assertIn('refusing to lower', err)
        self.assertIn('external-binary-unverified', err)

    def test_noncount_counters_decide_no_comparison_or_budget(self):
        # NaN never exceeds the tolerance, a negative reads as a saving,
        # and bool/string counts are not counts at all.
        for bad in (float('nan'), float('-inf'), -1, True, '999', 1.5):
            found = assets.violations('demo', budget(), report(allocations=bad))
            self.assertTrue(any('is not a count' in f for f in found), (bad, found))
            with tempfile.TemporaryDirectory() as tmp:
                left = Path(tmp) / 'before.json'; right = Path(tmp) / 'after.json'
                left.write_text(json.dumps(document(report())))
                right.write_text(json.dumps(document(report(instructions_user=bad))))
                args = type('Args', (), {'before': str(left), 'after': str(right), 'tolerance': 2.0})()
                code, _, err = capture(assets.command_compare, args)
            self.assertEqual(code, 1, (bad, err))
            self.assertIn('is not a count', err)

    def test_a_noncount_budget_line_refuses(self):
        found = assets.violations('demo', budget(allocation_calls=float('nan')), report(allocations=10**9))
        self.assertTrue(any('budget allocation_calls' in f and 'is not a count' in f for f in found), found)

    def test_lower_refuses_noncount_reports_and_budgets(self):
        for result_report, budgets_doc in (
            (report(allocations=float('nan')), {'demo': budget()}),
            (report(allocations='999'), {'demo': budget()}),
            (report('new-work', allocated_bytes=-1), {}),
            (report('new-work', work=0), {}),
            (report('new-work', work={'items': float('nan')}), {}),
            (report(), {'demo': budget(allocation_calls=float('nan'))}),
        ):
            with tempfile.TemporaryDirectory() as tmp:
                budgets_path = Path(tmp) / 'assets.json'
                budgets_path.write_text(json.dumps(
                    {'version': assets.BUDGET_VERSION, 'workloads': budgets_doc}))
                result = Path(tmp) / 'result.json'
                result.write_text(json.dumps(document(result_report)))
                with patch.object(assets, 'BUDGETS', budgets_path):
                    code, _, err = capture(assets.command_lower,
                                           type('Args', (), {'result': str(result)})())
            self.assertEqual(code, 1, err)
            self.assertIn('refusing to lower', err)

    def test_compare_refuses_a_record_without_a_workload_name(self):
        bare = report()
        del bare['workload']
        with tempfile.TemporaryDirectory() as tmp:
            left = Path(tmp) / 'before.json'; right = Path(tmp) / 'after.json'
            left.write_text(json.dumps(document(bare))); right.write_text(json.dumps(document(report())))
            args = type('Args', (), {'before': str(left), 'after': str(right), 'tolerance': 2.0})()
            code, _, err = capture(assets.command_compare, args)
        self.assertEqual(code, 1)
        self.assertIn('without a workload name', err)

    def test_a_bool_or_nan_work_count_decides_nothing(self):
        # True == 1 in Python: a bool work counter must not read as the
        # budgeted fixed-work count of 1 in either gate or comparison.
        for bad in (True, float('nan'), {'items': True}, {'items': float('nan')}):
            good = 1 if not isinstance(bad, dict) else {'items': 1}
            found = assets.violations('demo', budget(work=good), report(work=bad))
            self.assertTrue(any('work' in f and 'is not a count' in f for f in found), (bad, found))

    def test_lower_refuses_a_zero_new_workload_budget(self):
        with tempfile.TemporaryDirectory() as tmp:
            budgets_path = Path(tmp) / 'assets.json'
            budgets_path.write_text(json.dumps({'version': assets.BUDGET_VERSION, 'workloads': {}}))
            result = Path(tmp) / 'result.json'
            result.write_text(json.dumps(document(report('new-work', allocations=0, allocated_bytes=0))))
            with patch.object(assets, 'BUDGETS', budgets_path):
                code, _, err = capture(assets.command_lower, type('Args', (), {'result': str(result)})())
        self.assertEqual(code, 1)
        self.assertIn('zero budget', err)

    def test_lower_refuses_an_empty_work_table_for_a_new_workload(self):
        # any() over an empty dict is False, so an empty work table slipped
        # past the non-count check and minted a budget violations() always
        # refuses, failing unchanged code on every later check.
        with tempfile.TemporaryDirectory() as tmp:
            budgets_path = Path(tmp) / 'assets.json'
            budgets_path.write_text(json.dumps({'version': assets.BUDGET_VERSION, 'workloads': {}}))
            result = Path(tmp) / 'result.json'
            result.write_text(json.dumps(document(report('new-work', work={}))))
            with patch.object(assets, 'BUDGETS', budgets_path):
                code, _, err = capture(assets.command_lower, type('Args', (), {'result': str(result)})())
                stored = json.loads(budgets_path.read_text())
        self.assertEqual(code, 1)
        self.assertIn('work', err)
        self.assertEqual(stored['workloads'], {})


if __name__ == '__main__':
    unittest.main()
