"""Contract tests for the simulation performance budget tool.

The tool decides whether a change made the simulation do more work, so its own
rules are checked here: what counts as a budget violation, that a budget may
only go down against the committed one, and that a budget measured on other
inputs is not a comparison. Every case runs on synthetic reports: no original
assets, no `perf` and no measurement are needed.

    python3 -m unittest discover -s tools/perf -p 'test_*.py'
"""

import importlib.util
import json
import subprocess
import tempfile
import unittest
from pathlib import Path
import unittest.mock as mock
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location('perf_sim_run', HERE / 'sim_run.py')
sim_run = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(sim_run)


def report(**overrides):
    """One measured workload, as the bench binary reports it."""
    base = {
        'workload': 'sim-script-vm-v1',
        'digest': 'cbf29ce484225242',
        'executed': False,
        'allocations': 1,
        'reallocations': 0,
        'allocated_bytes': 42,
    }
    base.update(overrides)
    return base


class BudgetTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def committed(self):
        """The budgets as they are committed in the repository."""
        return json.loads(sim_run.BUDGETS.read_text())

    def write(self, document):
        path = self.root / 'sim.json'
        path.write_text(json.dumps(document))
        return path

    def check(self, reports, modes, budgets=None, committed=None, with_assets=False):
        """Run the gate against `budgets`, comparing with the `committed` copy."""
        budgets = self.committed() if budgets is None else budgets
        committed = self.committed() if committed is None else committed
        with patch.object(sim_run, 'BUDGETS', self.write(budgets)), \
                patch.object(sim_run, 'committed_budgets', lambda: committed):
            return sim_run.check(reports, modes, with_assets)

    def test_a_workload_inside_its_budget_has_no_failure(self):
        budget = self.committed()['workloads']['script-vm baseline']
        failures = self.check([report(digest=budget['digest'],
                                      allocations=budget['allocations'],
                                      reallocations=budget['reallocations'],
                                      allocated_bytes=budget['allocated_bytes'])],
                               ['script-vm baseline'])
        self.assertEqual(failures, [])

    def test_a_changed_digest_is_a_failure(self):
        failures = self.check([report(digest='0' * 16)], ['script-vm baseline'])
        self.assertEqual(len(failures), 1, failures)
        self.assertIn('digest', failures[0])

    def test_a_counter_over_its_budget_is_a_failure(self):
        budget = self.committed()['workloads']['script-vm baseline']
        failures = self.check([report(digest=budget['digest'],
                                      allocations=budget['allocations'] + 1,
                                      reallocations=budget['reallocations'],
                                      allocated_bytes=budget['allocated_bytes'])],
                               ['script-vm baseline'])
        self.assertEqual(len(failures), 1, failures)
        self.assertIn('exceeds the budget', failures[0])

    def test_noncount_counters_refuse_instead_of_passing(self):
        budget = self.committed()['workloads']['script-vm baseline']
        for bad in (float('nan'), float('-inf'), -1, True, '999999999', 1.5):
            failures = self.check([report(digest=budget['digest'], allocations=bad,
                                          reallocations=budget['reallocations'],
                                          allocated_bytes=budget['allocated_bytes'])],
                                  ['script-vm baseline'])
            self.assertTrue(any('is not a count' in f for f in failures), (bad, failures))

    def test_a_nan_budget_and_missing_table_refuse(self):
        budget = self.committed()['workloads']['script-vm baseline']
        nan_budgets = self.committed()
        nan_budgets['workloads']['script-vm baseline']['allocations'] = float('nan')
        failures = self.check([report(digest=budget['digest'], allocations=10**9,
                                      reallocations=budget['reallocations'],
                                      allocated_bytes=budget['allocated_bytes'])],
                               ['script-vm baseline'], budgets=nan_budgets)
        self.assertTrue(any('budget' in f and 'is not a count' in f for f in failures), failures)
        for broken in ({'version': 1}, {'version': 1, 'workloads': []}):
            failures = self.check([report(digest=budget['digest'])],
                                  ['script-vm baseline'], budgets=broken)
            self.assertTrue(any('no workloads table' in f for f in failures), failures)

    def test_a_workload_without_a_budget_is_a_failure(self):
        failures = self.check([report(workload='not-a-workload')], ['not-a-workload'])
        self.assertEqual(len(failures), 1, failures)
        self.assertIn('no budget', failures[0])

    def human03(self, mode, **overrides):
        budget = self.committed()['workloads'][mode]
        base = {
            'workload': 'sim-human03-v1',
            'ticks': int(mode.split()[1]),
            'tick_reached': int(mode.split()[1]),
            'vision_cell_visits': budget['vision_cell_visits'],
            'digest': budget['digest'],
            'allocations': budget['allocations'],
            'reallocations': budget['reallocations'],
            'allocated_bytes': budget['allocated_bytes'],
        }
        base.update(overrides)
        return base

    def test_a_ticked_report_that_never_moved_the_clock_is_refused(self):
        # Claiming 4096 ticks while tick_reached stays at the startup tick
        # means the clock never stepped: the counters are startup counters
        # judged against a ticked budget.
        for reached in (0, 4095, '4096', None):
            with self.subTest(reached=reached):
                failures = self.check([self.human03('human03 4096', tick_reached=reached)], ['human03 4096'])
                self.assertEqual(len(failures), 1, failures)
                self.assertIn('mispaired', failures[0])
        failures = self.check([self.human03('human03 0', tick_reached=4096)], ['human03 0'])
        self.assertTrue(any('mispaired' in failure for failure in failures), failures)

    def test_a_human03_report_with_a_bool_or_float_ticks_is_refused(self):
        # True == 1 and 4096.0 == 4096, so an equality-only pairing would
        # judge this report against the ticked budget it did not ask for.
        for ticks in (True, 4096.0):
            with self.subTest(ticks=ticks):
                failures = self.check([self.human03('human03 4096', ticks=ticks)], ['human03 4096'])
                self.assertEqual(len(failures), 1, failures)
                self.assertIn('mispaired', failures[0])

    def test_a_script_vm_report_with_an_integer_executed_flag_is_refused(self):
        # 1 == True, so an equality-only pairing would judge the baseline
        # flag against the run variant's budget.
        failures = self.check([report(executed=1)], ['script-vm run'])
        self.assertEqual(len(failures), 1, failures)
        self.assertIn('mispaired', failures[0])

    def test_a_human03_report_without_tick_reached_is_refused(self):
        bare = self.human03('human03 4096')
        del bare['tick_reached']
        failures = self.check([bare], ['human03 4096'])
        self.assertEqual(len(failures), 1, failures)
        self.assertIn('naming no tick_reached', failures[0])

    def test_a_ticked_run_reporting_no_vision_work_is_refused(self):
        # Each tick samples vision, so zero cell visits on a ticked run
        # means the sampled work never ran; a zero-tick run legitimately
        # reports zero.
        failures = self.check([self.human03('human03 4096', vision_cell_visits=0)], ['human03 4096'])
        self.assertEqual(len(failures), 1, failures)
        self.assertIn('vision_cell_visits is zero', failures[0])
        self.assertEqual(self.check([self.human03('human03 0')], ['human03 0']), [])

    def test_an_all_zero_run_did_no_counted_work(self):
        budget = self.committed()['workloads']['script-vm baseline']
        failures = self.check([report(digest=budget['digest'], allocations=0, reallocations=0, allocated_bytes=0)], ['script-vm baseline'])
        self.assertTrue(any('every counter is zero' in f for f in failures), failures)

    def test_fewer_reports_than_modes_is_refused(self):
        failures = self.check([], ['script-vm baseline', 'script-vm run'])
        self.assertEqual(len(failures), 1, failures)
        self.assertIn('refusing the run', failures[0])

    def test_an_empty_run_is_refused(self):
        # Zero reports for zero modes measures nothing: an empty run must
        # not read as a pass that gated no work.
        failures = self.check([], [])
        self.assertEqual(len(failures), 1, failures)
        self.assertIn('no modes measured', failures[0])

    def test_a_budgeted_counter_missing_from_a_report_is_refused(self):
        failures = self.check([self.human03('human03 4096')], ['human03 4096'])
        self.assertEqual(failures, [])
        bare = self.human03('human03 4096')
        del bare['vision_cell_visits']
        failures = self.check([bare], ['human03 4096'])
        self.assertEqual(len(failures), 1, failures)
        self.assertIn('vision_cell_visits not reported', failures[0])

    def test_a_budget_above_the_committed_one_is_a_failure(self):
        # The committed budgets only go down; a file that raised one is refused
        # even when the measurement is inside it.
        committed = self.committed()
        raised = json.loads(json.dumps(committed))
        raised['workloads']['script-vm baseline']['allocations'] += 1
        failures = self.check([report()], ['script-vm baseline'],
                               budgets=raised, committed=committed)
        self.assertEqual(len(failures), 1, failures)
        self.assertIn('budgets only go down', failures[0])

    def test_missing_committed_budgets_refuse_instead_of_passing(self):
        # The budget file is tracked, so no committed copy means git could
        # not be read: a raise then passes unchecked unless refused. The
        # check() helper patches committed_budgets to its argument, so pass
        # the sentinel through a direct patch instead.
        budget = self.committed()['workloads']['script-vm baseline']
        good = report(digest=budget['digest'], allocations=budget['allocations'],
                      reallocations=budget['reallocations'], allocated_bytes=budget['allocated_bytes'])
        with patch.object(sim_run, 'BUDGETS', self.write(self.committed())), \
                patch.object(sim_run, 'committed_budgets', lambda: None):
            failures = sim_run.check([good], ['script-vm baseline'], False)
        self.assertTrue(any('no committed budgets' in f and 'refusing' in f for f in failures), failures)

    def test_budgets_measured_on_other_inputs_are_not_a_comparison(self):
        measured = {'install_exe_sha256': 'a' * 64, 'map_sha256': 'b' * 64}
        with patch.object(sim_run, 'input_identities', lambda: measured):
            failures = self.check([report()], ['script-vm baseline'], with_assets=True)
        inputs = [failure for failure in failures if failure.startswith('input ')]
        self.assertEqual(len(inputs), 2, failures)
        # The remaining budgeted modes were not measured either: a full
        # run dropping them must not pass vacuously for them.
        self.assertTrue(all('budgeted but not measured' in failure
                            for failure in failures if not failure.startswith('input ')), failures)


    def test_a_budgeted_counter_missing_from_the_report_is_a_failure(self):
        # A report without a budgeted counter cannot clear it: the work that
        # would charge it may not have run.
        bare = self.human03('human03 4096')
        del bare['vision_cell_visits']
        failures = self.check([bare], ['human03 4096'])
        self.assertTrue(any('vision_cell_visits' in f and 'not reported' in f for f in failures), failures)

    def test_fewer_results_than_modes_is_refused_whole(self):
        failures = self.check([report()], ['script-vm baseline', 'script-vm run'])
        self.assertEqual(len(failures), 1, failures)
        self.assertIn('refusing a short run', failures[0])

    def test_a_name_carrying_the_bare_name_is_refused_whole(self):
        # A substring match on the bare workload name let a report named
        # like 'sim-script-vm-v1-x' skip the executed-variant check and
        # pass under the baseline budget.
        budget = self.committed()['workloads']['script-vm baseline']
        failures = self.check([report(workload='sim-script-vm-v1-x', digest=budget['digest'],
                                      allocations=budget['allocations'],
                                      reallocations=budget['reallocations'],
                                      allocated_bytes=budget['allocated_bytes'],
                                      executed=True)],
                               ['script-vm baseline'])
        self.assertEqual(len(failures), 1, failures)
        self.assertIn('mispaired', failures[0])

    def test_a_budgeted_mode_not_measured_is_refused_on_a_full_run(self):
        budgets = self.committed()
        budgets['workloads'] = {'script-vm baseline': budgets['workloads']['script-vm baseline'],
                                'script-vm run': budgets['workloads']['script-vm run']}
        measured = {'install_exe_sha256': budgets['inputs']['install_exe_sha256'],
                    'map_sha256': budgets['inputs']['map_sha256']}
        with patch.object(sim_run, 'input_identities', lambda: measured):
            failures = self.check([report()], ['script-vm baseline'], budgets=budgets, committed=budgets, with_assets=True)
        self.assertTrue(any('script-vm run' in f and 'budgeted but not measured' in f for f in failures), failures)

    def test_a_report_for_another_workload_is_refused_whole(self):
        budget = self.committed()['workloads']['script-vm baseline']
        failures = self.check([report(workload='someone-else', digest=budget['digest'])],
                               ['script-vm baseline'])
        self.assertEqual(len(failures), 1, failures)
        self.assertIn('mispaired', failures[0])

    def test_a_counter_with_no_budget_is_ungated_not_skipped(self):
        budget = self.committed()['workloads']['script-vm baseline']
        stripped = json.loads(json.dumps(self.committed()))
        del stripped['workloads']['script-vm baseline']['allocations']
        failures = self.check([report(digest=budget['digest'], allocations=999999)],
                               ['script-vm baseline'], budgets=stripped,
                               committed=stripped)
        self.assertTrue(any('allocations' in f and 'no budget' in f for f in failures), failures)

    def test_a_report_without_a_digest_is_refused_not_a_crash(self):
        failures = self.check([{'workload': 'sim-script-vm-v1', 'executed': False, 'allocations': 1, 'reallocations': 0, 'allocated_bytes': 42}],
                              ['script-vm baseline'])
        self.assertTrue(any('digest' in f and 'refusing' in f for f in failures), failures)

    def test_a_report_naming_no_workload_is_refused_whole(self):
        budget = self.committed()['workloads']['script-vm baseline']
        bare = report(digest=budget['digest'])
        del bare['workload']
        failures = self.check([bare], ['script-vm baseline'])
        self.assertEqual(len(failures), 1, failures)
        self.assertIn('naming no workload', failures[0])


class ReportBuildModeTests(unittest.TestCase):
    def test_instructions_stamps_the_release_profile_beside_the_figures(self):
        completed = subprocess.CompletedProcess(
            [], 0, stdout='{"workload":"sim-script-vm-v1","allocations":1}')

        def fake_run(*args, **kwargs):
            (sim_run.RESULTS / 'stat.txt').write_text('1234,,instructions:u,100,100.00,,\n')
            return completed

        with tempfile.TemporaryDirectory() as directory, \
                patch.object(sim_run, 'RESULTS', Path(directory)), \
                patch.object(sim_run.subprocess, 'run', fake_run):
            report = sim_run.instructions(Path('bench'), 'script-vm baseline')
        self.assertEqual(report['profile'], 'release-o3-thin-lto')
        self.assertEqual(report['instructions_user'], 1234)


class InstructionCountTests(unittest.TestCase):
    def test_more_than_one_instructions_line_is_refused(self):
        # One count was asked for; a second line is a mixed file and
        # the first count must not be read as this run's.
        with self.assertRaisesRegex(RuntimeError, 'more than one'):
            sim_run.instruction_count('289643,,instructions:u,410560,100.00,,\n289644,,instructions:u,410560,100.00,,\n')

    def test_a_counted_window_is_read(self):
        self.assertEqual(sim_run.instruction_count('289643,,instructions:u,410560,100.00,,\n'), 289643)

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
                    sim_run.instruction_count(text)


class MispairedVariantTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def committed(self):
        return json.loads(sim_run.BUDGETS.read_text())

    def write(self, document):
        path = self.root / 'sim.json'
        path.write_text(json.dumps(document))
        return path

    def check(self, reports, modes, budgets=None, committed=None, with_assets=False):
        budgets = self.committed() if budgets is None else budgets
        committed = self.committed() if committed is None else committed
        with patch.object(sim_run, 'BUDGETS', self.write(budgets)), \
                patch.object(sim_run, 'committed_budgets', lambda: committed):
            return sim_run.check(reports, modes, with_assets)

    def test_a_report_for_other_ticks_is_refused(self):
        base = dict(self.committed()['workloads']['human03 4096'])
        budgets = self.committed()
        budgets['workloads'] = {'human03 4096': base}
        wrong = report(digest=base['digest'], workload='sim-human03-v1', ticks=0,
                       allocations=base['allocations'], reallocations=base['reallocations'],
                       allocated_bytes=base['allocated_bytes'])
        failures = self.check([wrong], ['human03 4096'], budgets=budgets, committed=budgets, with_assets=True)
        self.assertTrue(any('mispaired' in f for f in failures), failures)

    def test_a_report_naming_no_variant_is_refused(self):
        # A load/baseline/0-tick report carries the same bare workload name;
        # without its stage/executed/ticks discriminator it must not be
        # judged against a parse/run/4096-tick budget by position alone.
        for mode, name in (('script-front-end parse', 'sim-script-front-end-v1'),
                           ('script-vm run', 'sim-script-vm-v1'),
                           ('human03 4096', 'sim-human03-v1')):
            with self.subTest(mode=mode):
                budget = self.committed()['workloads'][mode]
                bare = report(workload=name, digest=budget['digest'],
                              allocations=budget['allocations'],
                              reallocations=budget['reallocations'],
                              allocated_bytes=budget['allocated_bytes'])
                bare.pop('executed', None)
                failures = self.check([bare], [mode])
                self.assertTrue(any('mispaired' in f for f in failures), failures)

    def test_a_budget_without_input_identities_is_refused(self):
        budgets = self.committed()
        del budgets['inputs']
        failures = self.check([report()], ['script-vm baseline'], budgets=budgets, committed=budgets, with_assets=True)
        self.assertTrue(any('no inputs identities' in f for f in failures), failures)


class StaleStatTests(unittest.TestCase):
    def test_a_stale_stat_is_not_read_as_this_runs_count(self):
        with tempfile.TemporaryDirectory() as tmp:
            stat = Path(tmp) / 'stat.txt'
            stat.write_text('777777,,instructions:u,1,100.00,,\n')
            done = type('Done', (), {'stdout': json.dumps({'workload': 'script-vm baseline'})})()
            with mock.patch.object(sim_run, 'RESULTS', Path(tmp)), mock.patch.object(sim_run.subprocess, 'run', return_value=done):
                with self.assertRaisesRegex(RuntimeError, 'perf wrote no stat'):
                    sim_run.instructions(Path('binary'), 'script-vm baseline')
            self.assertFalse(stat.exists())

    def test_a_mispaired_report_is_not_counted_as_this_mode(self):
        # Without --check the measured report lands in sim.json: a report
        # for another workload (or variant) carrying this mode's perf
        # count would read as this mode's verdict. Refuse it at measure
        # time, as assets.py does.
        with tempfile.TemporaryDirectory() as tmp:
            done = type('Done', (), {'stdout': json.dumps(
                {'workload': 'sim-script-vm-v1-x', 'executed': True})})()
            def fake_run(*args, **kwargs):
                Path(tmp, 'stat.txt').write_text('777777,,instructions:u,1,100.00,,\n')
                return done
            with mock.patch.object(sim_run, 'RESULTS', Path(tmp)), \
                    mock.patch.object(sim_run.subprocess, 'run', side_effect=fake_run), \
                    mock.patch.object(sim_run, 'host_target_level', lambda: None):
                with self.assertRaisesRegex(RuntimeError, 'mispaired'):
                    sim_run.instructions(Path('binary'), 'script-vm baseline')

    def test_run_clears_the_stat_before_perf(self):
        src = Path(sim_run.__file__).read_text()
        self.assertIn('stat.unlink(missing_ok=True)', src.split('def instructions')[1].split('def sha256_of')[0])

    def test_main_clears_the_stale_result_before_the_build(self):
        # A failed build must not leave last run's sim.json readable as
        # this run's verdict.
        src = Path(sim_run.__file__).read_text()
        main_src = src.split('def main')[1]
        self.assertLess(main_src.index("(RESULTS / 'sim.json').unlink"),
                        main_src.index("'cargo', 'build'"))


if __name__ == '__main__':
    unittest.main()
