"""Check that scanner errors and blocking findings cannot produce a green build."""
import unittest
from unittest.mock import patch

from osv_policy import check, workspace_licenses


class ScanPolicy(unittest.TestCase):
    def setUp(self):
        self.item = {"package": {"name": "demo"}}
        self.report = {"results": [{"packages": [self.item]}],
                       "experimental_config": {"licenses": {"allowlist": ["MIT"]}}}

    def local_report(self):
        self.report["results"][0]["source"] = {"path": "/github/workspace/Cargo.lock"}
        self.report["experimental_config"]["licenses"]["allowlist"] = ["AGPL-3.0-only"]
        self.item.update(package={"name": "strata-contracts", "version": "0.1.0",
                                  "ecosystem": "crates.io"}, license_violations=["UNKNOWN"])

    def test_registry_collision_cannot_inherit_the_workspace_license(self):
        name, version = next(iter(workspace_licenses()))
        package = {"name": name, "version": version}
        lock = {"package": [package, dict(package, source="registry+example")]}
        with patch("osv_policy.tomllib.loads", return_value=lock):
            self.assertNotIn((name, version), workspace_licenses())

    def test_unpublished_member_uses_manifest_even_when_osv_exits_nonzero(self):
        self.local_report()
        check(self.report, True, workspace_licenses())

    def test_local_license_cannot_mask_high_severity(self):
        self.local_report()
        self.item["groups"] = [{"ids": ["high"], "max_severity": "8.0"}]
        with self.assertRaisesRegex(ValueError, "high"):
            check(self.report, True, workspace_licenses())

    def test_unknown_external_or_unapproved_license_is_blocked(self):
        licenses = workspace_licenses()
        for field, value in [("name", "third-party"), ("version", "0.1.1"), ("ecosystem", "PyPI")]:
            self.local_report()
            self.item["package"][field] = value
            with self.assertRaisesRegex(ValueError, "UNKNOWN"):
                check(self.report, True, licenses)
        self.local_report()
        self.report["results"][0]["source"]["path"] = "vendor/Cargo.lock"
        with self.assertRaisesRegex(ValueError, "UNKNOWN"):
            check(self.report, True, licenses)
        self.local_report()
        self.report["experimental_config"]["licenses"]["allowlist"] = ["MIT"]
        with self.assertRaisesRegex(ValueError, "UNKNOWN"):
            check(self.report, True, licenses)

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
