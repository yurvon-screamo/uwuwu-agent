#!/usr/bin/env python3
"""Pins for #2635: adaptive PG17+ batch, loud PARTIAL failure, bash helper call.

Run: python3 skills/use-railway/scripts/analyze-postgres.test.py
No network, no Railway auth required.
"""

import importlib.util
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from unittest import mock

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, SCRIPT_DIR)

spec = importlib.util.spec_from_file_location(
    "analyze_postgres", os.path.join(SCRIPT_DIR, "analyze-postgres.py")
)
ap = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ap)

import dal  # noqa: E402

PG17_CAPS = {"has_checkpointer": True, "blk_style": "shared", "vacuum_style": "bytes"}
LEGACY_CAPS = {"has_checkpointer": False, "blk_style": "plain", "vacuum_style": "tuples"}


class BuildAnalysisQueryCapsTest(unittest.TestCase):
    def test_pg17_caps_use_checkpointer_io_and_shared_blk(self):
        # Arrange / Act
        query = ap.build_analysis_query(PG17_CAPS)

        # Assert: PG17+ fragments, no bare legacy blk columns.
        self.assertIn("pg_stat_checkpointer", query)
        self.assertIn("FROM pg_stat_io", query)
        # Both pg_stat_io aggregates keep the full filter and key/source pairing.
        self.assertEqual(query.count("backend_type = 'client backend'"), 2)
        self.assertEqual(query.count("context = 'normal'"), 2)
        self.assertEqual(query.count("object = 'relation'"), 2)
        self.assertIn("'buffers_backend', (SELECT COALESCE(SUM(writes), 0) FROM pg_stat_io", query)
        self.assertIn("'buffers_backend_fsync', (SELECT COALESCE(SUM(fsyncs), 0) FROM pg_stat_io", query)
        self.assertIn("shared_blk_read_time", query)
        self.assertIn("local_blk_read_time", query)
        self.assertIn("temp_blk_read_time", query)
        self.assertIn("max_dead_tuple_bytes", query)
        self.assertIsNone(re.search(r"(?<![a-z_])blk_read_time(?![a-z_])", query))

    def test_legacy_caps_keep_pre17_fragments(self):
        # Arrange / Act
        query = ap.build_analysis_query(LEGACY_CAPS)

        # Assert
        self.assertNotIn("pg_stat_checkpointer", query)
        self.assertIn("FROM pg_stat_bgwriter", query)
        self.assertIn("max_dead_tuples", query)
        self.assertIsNotNone(re.search(r"(?<![a-z_])blk_read_time(?![a-z_])", query))

    def test_none_caps_do_not_reference_missing_columns(self):
        # Arrange / Act
        query = ap.build_analysis_query(
            {"has_checkpointer": False, "blk_style": "none", "vacuum_style": "none"}
        )

        # Assert: no references to columns a none-style server lacks,
        # vacuum dead fields are zeroed keys, not column references.
        self.assertNotIn("pg_stat_checkpointer", query)
        self.assertNotIn("shared_blk_read_time", query)
        self.assertIsNone(re.search(r"(?<![a-z_])blk_read_time(?![a-z_])", query))
        self.assertNotIn("p.max_dead_tuples", query)
        self.assertNotIn("p.max_dead_tuple_bytes", query)
        self.assertIn("'max_dead_tuple_bytes', 0", query)


class FetchServerCapabilitiesTest(unittest.TestCase):
    def test_probe_error_returns_reason_not_caps(self):
        with mock.patch.object(ap, "run_psql_query_safe", return_value=(1, "", "boom")):
            caps, err = ap.fetch_server_capabilities("svc")
        self.assertIsNone(caps)
        self.assertIn("capability probe failed", err)
        self.assertIn("boom", err)

    def test_empty_probe_output_is_error(self):
        with mock.patch.object(ap, "run_psql_query_safe", return_value=(0, "", "")):
            caps, err = ap.fetch_server_capabilities("svc")
        self.assertIsNone(caps)
        self.assertIn("capability probe failed", err)

    def test_incomplete_probe_json_is_error(self):
        with mock.patch.object(
            ap, "run_psql_query_safe", return_value=(0, '{"blk_style": "shared"}', "")
        ):
            caps, err = ap.fetch_server_capabilities("svc")
        self.assertIsNone(caps)
        self.assertIn("capability probe failed", err)

    def test_probe_query_uses_pg_catalog_columns(self):
        # The probe itself is the mechanism: capture the SQL actually sent.
        captured = {}

        def fake_run(service, query, timeout=60):
            captured["query"] = query
            return 0, '{"has_checkpointer": true, "blk_style": "shared", "vacuum_style": "bytes"}', ""

        with mock.patch.object(ap, "run_psql_query_safe", side_effect=fake_run):
            caps, err = ap.fetch_server_capabilities("svc")
        self.assertEqual(err, "")
        query = captured["query"]
        self.assertIn("pg_class", query)
        self.assertIn("pg_attribute", query)
        self.assertNotIn("information_schema", query)
        self.assertIn("pg_stat_checkpointer", query)
        self.assertIn("shared_blk_read_time", query)
        self.assertIn("max_dead_tuple_bytes", query)
        self.assertIn("max_dead_tuples", query)
        # The shipped constant is the same probe.
        self.assertEqual(query, ap.CAPABILITY_PROBE_QUERY)

    def test_probe_noise_around_json_parses(self):
        out = 'ssh banner\n{"has_checkpointer": true, "blk_style": "shared", "vacuum_style": "bytes"}'
        with mock.patch.object(ap, "run_psql_query_safe", return_value=(0, out, "")):
            caps, err = ap.fetch_server_capabilities("svc")
        self.assertEqual(err, "")
        self.assertEqual(caps["blk_style"], "shared")


class ParseBatchedAnalysisTest(unittest.TestCase):
    def _result(self):
        return ap.AnalysisResult(service="svc", db_type="postgres", timestamp="t")

    def test_progress_vacuum_byte_style_keys_follow_server(self):
        result = self._result()
        ap.parse_batched_analysis(
            {"progress_vacuum": [{"pid": 1, "max_dead_tuple_bytes": 10,
                                  "dead_tuple_bytes": 3, "num_dead_item_ids": 2}]},
            result,
        )
        entry = result.progress_vacuum[0]
        self.assertEqual(entry["max_dead_tuple_bytes"], 10)
        self.assertEqual(entry["dead_tuple_bytes"], 3)
        self.assertEqual(entry["num_dead_item_ids"], 2)
        self.assertNotIn("max_dead_tuples", entry)

    def test_progress_vacuum_tuple_style_keys_follow_server(self):
        result = self._result()
        ap.parse_batched_analysis(
            {"progress_vacuum": [{"pid": 1, "max_dead_tuples": 7, "num_dead_tuples": 4}]},
            result,
        )
        entry = result.progress_vacuum[0]
        self.assertEqual(entry["max_dead_tuples"], 7)
        self.assertNotIn("max_dead_tuple_bytes", entry)


class JsonFromStdoutTest(unittest.TestCase):
    def test_tolerates_prefix_and_trailing_garbage(self):
        self.assertEqual(ap._json_from_stdout('noise\n{"a": 1} trailing {junk'), {"a": 1})

    def test_no_object_raises(self):
        with self.assertRaises(ValueError):
            ap._json_from_stdout("no json here")


class SshNoiseStripTest(unittest.TestCase):
    def test_run_ssh_query_strips_noise_at_boundary(self):
        # The strip is applied inside run_ssh_query, not only in the helper:
        # stub the transport one level below and inspect the returned stderr.
        noise = ("--native flag is deprecated\n"
                 "Using SSH key from file /home/x/.ssh/id\n"
                 "real error line")
        with mock.patch.object(dal, "run_railway_command", return_value=(0, "ok", noise)):
            code, stdout, stderr = dal.run_ssh_query("svc", "echo ok")
        self.assertEqual(code, 0)
        self.assertEqual(stdout, "ok")
        self.assertNotIn("--native", stderr)
        self.assertNotIn("SSH key", stderr)
        self.assertIn("real error line", stderr)

    def test_cli_noise_dropped_real_error_kept(self):
        err = ("--native flag is deprecated\n"
               "Using SSH key from file /home/x/.ssh/id\n"
               "ERROR: relation pg_stat_bgwriter does not exist")
        cleaned = dal._strip_ssh_noise(err)
        self.assertNotIn("--native", cleaned)
        self.assertNotIn("SSH key", cleaned)
        self.assertIn("does not exist", cleaned)


class PartialReportTest(unittest.TestCase):
    def _failed_result(self):
        result = ap.AnalysisResult(service="svc", db_type="postgres", timestamp="t")
        result.collection_status["database_query"] = {
            "status": "error", "error": "capability probe failed: boom"}
        return result

    def test_format_report_marks_partial_in_header(self):
        report = ap.format_report(self._failed_result())
        header = "\n".join(report.splitlines()[:10])
        self.assertIn("PARTIAL REPORT", header)

    def test_success_report_has_no_partial_banner(self):
        result = self._failed_result()
        result.collection_status["database_query"] = {"status": "success"}
        self.assertNotIn("PARTIAL REPORT", ap.format_report(result))

    def test_main_returns_1_and_prints_partial_on_db_error(self):
        with mock.patch.object(ap, "analyze_postgres", return_value=self._failed_result()), \
                mock.patch.object(sys, "argv", ["analyze-postgres.py", "--service", "svc"]):
            buf = io.StringIO()
            with redirect_stdout(buf):
                code = ap.main()
        self.assertEqual(code, 1)
        self.assertIn("PARTIAL REPORT", buf.getvalue())

    def test_main_json_mode_prints_valid_json_and_returns_1(self):
        with mock.patch.object(ap, "analyze_postgres", return_value=self._failed_result()), \
                mock.patch.object(sys, "argv", ["analyze-postgres.py", "--service", "svc", "--json"]):
            buf = io.StringIO()
            with redirect_stdout(buf):
                code = ap.main()
        self.assertEqual(code, 1)
        parsed = json.loads(buf.getvalue())
        self.assertEqual(parsed["collection_status"]["database_query"]["status"], "error")

    def test_main_returns_0_on_db_success(self):
        result = self._failed_result()
        result.collection_status["database_query"] = {"status": "success"}
        with mock.patch.object(ap, "analyze_postgres", return_value=result), \
                mock.patch.object(sys, "argv", ["analyze-postgres.py", "--service", "svc"]):
            buf = io.StringIO()
            with redirect_stdout(buf):
                code = ap.main()
        self.assertEqual(code, 0)


class RailwayApiHelperCallTest(unittest.TestCase):
    def test_all_callers_invoke_helper_via_bash(self):
        # All 7 call sites (dal x3, analyze-postgres x4) go through bash;
        # counting them catches a new direct-path call site slipping in.
        expected = {"dal.py": 3, "analyze-postgres.py": 4}
        for name, count in expected.items():
            with open(os.path.join(SCRIPT_DIR, name)) as fh:
                source = fh.read()
            self.assertNotRegex(source, r"\[\s*api_script\s*,")
            self.assertEqual(source.count('["bash", api_script'), count, name)

    def test_helper_is_executable_in_checkout(self):
        path = os.path.join(SCRIPT_DIR, "railway-api.sh")
        self.assertTrue(os.access(path, os.X_OK), "railway-api.sh must carry +x")

    def test_bash_invocation_reaches_script_without_x_bit(self):
        with tempfile.TemporaryDirectory() as tmp:
            target = os.path.join(tmp, "railway-api.sh")
            shutil.copy(os.path.join(SCRIPT_DIR, "railway-api.sh"), target)
            os.chmod(target, 0o644)
            home = os.path.join(tmp, "home")
            os.makedirs(home)
            # Hermetic PATH (#2665): without `railway` on PATH the helper
            # takes its curl fallback and its own error JSON is what this
            # pin asserts; the agent machine's CLI would otherwise take
            # the `railway api` shim path and error to stderr instead.
            bindir = os.path.join(tmp, "bin")
            os.makedirs(bindir)
            env = dict(os.environ, HOME=home, PATH=bindir + ":/usr/bin:/bin")
            proc = subprocess.run(
                ["bash", target, "query {}", "{}"],
                capture_output=True, text=True, timeout=30, env=env)
        self.assertNotIn("Permission denied", proc.stderr)
        self.assertIn("error", proc.stdout)


class SharedBuffersRecommendationTest(unittest.TestCase):
    def _result_with_sb(self, mb):
        result = ap.AnalysisResult(service="svc", db_type="postgres", timestamp="t")
        result.memory_config = {"shared_buffers": {"mb": mb}}
        result.cpu_memory = {"memory_gb": 4}
        return result

    def test_no_25_percent_recipe_or_alter_system_low_branch(self):
        recs = json.dumps(ap.generate_recommendations(self._result_with_sb(64)))
        self.assertNotIn("25% of RAM", recs)
        self.assertNotIn("ALTER SYSTEM SET shared_buffers", recs)

    def test_no_25_percent_recipe_or_alter_system_mid_branch(self):
        recs = json.dumps(ap.generate_recommendations(self._result_with_sb(200)))
        self.assertNotIn("25% of RAM", recs)
        self.assertNotIn("ALTER SYSTEM SET shared_buffers", recs)

    def test_no_25_percent_recipe_in_config_table(self):
        report = ap.format_report(self._result_with_sb(200))
        self.assertNotIn("25% of RAM", report)
        self.assertIn("sized to working set (no fixed % on Railway)", report)


if __name__ == "__main__":
    unittest.main(verbosity=2)
