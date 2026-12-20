"""Check that scanner errors and blocking findings cannot produce a green build."""
import unittest

from osv_policy import check


class ScanPolicy(unittest.TestCase):
    def setUp(self):
        self.item = {"package": {"name": "demo"}}
        self.report = {"results": [{"packages": [self.item]}],
                       "experimental_config": {"licenses": {"allowlist": ["MIT"]}}}

    def test_success_and_moderate(self):
        check(self.report, False)
        self.item["groups"] = [{"ids": ["example"], "max_severity": "6.9"}]
        check(self.report, True)

    def test_blocking_advisory(self):
        for score in ["7.0", "9.8", "", "NaN"]:
            self.item["groups"] = [{"ids": ["example"], "max_severity": score}]
            with self.assertRaises(ValueError):
                check(self.report, True)

    def test_license_violation(self):
        self.item["license_violations"] = ["unreviewed"]
        with self.assertRaises(ValueError):
            check(self.report, False)

    def test_failed_or_empty_scan(self):
        with self.assertRaises(ValueError):
            check(self.report, True)
        self.report["results"] = []
        with self.assertRaises(ValueError):
            check(self.report, False)
