"""Regression tests for the source checks shared by the four checkouts."""

from pathlib import Path
import subprocess
import tempfile
import unittest

from check_docs import check_source, checkout


class Documentation(unittest.TestCase):
    def setUp(self):
        self.guides = {
            "README.md": (
                "## Start here\n[Install](docs/start.md#first-machine)\n"
                "## Features\n- Share compute\n[Details](FEATURES.md) [Agents](AGENTS.md)\n"
            ),
            "docs/start.md": "# First machine\n[Examples](../examples/)\n",
            "examples/job.json": None,
            "AGENTS.md": "[Guide](README.md#features) [Tasks](FEATURES.md)",
            "FEATURES.md": "# Features\n- CPU",
        }

    def test_standalone(self):
        self.assertEqual(check_source(self.guides), 4)

    def test_cli_inventory_ignores_examples_and_rejects_stale_commands(self):
        path = "crates/compute-server/src/control.rs"
        files = {
            **self.guides,
            path: "enum Cmd {\n    HealthCheck {\n    },\n    Serve,\n}",
        }
        table = (
            "| Command | Purpose | Check |\n| `health-check`, `serve` | Start | Ready |"
        )
        check_source({**files, "docs/commands.md": table})
        for bad in (table.replace("serve", "run"), "```\n" + table + "\n```", ""):
            with self.subTest(bad=bad), self.assertRaisesRegex(ValueError, "serve"):
                check_source({**files, "docs/commands.md": bad})

    def test_local_machine_tools_are_documented_separately(self):
        path = "crates/compute-client/src/mcp.rs"
        files = {
            **self.guides,
            path: (
                'fn tools() { tool::<Empty>("pool_catalog", "List", true),'
                ' tool::<Confirmed<Empty>>("pool_machine_stop", "Stop", false) }'
            ),
        }
        table = "| Session | Tool | Details |\n"
        guide = (
            "## Consumer MCP\n" + table + "| Monitor | `pool_catalog` | List |\n"
            "## Provider MCP\n" + table + "| Operator | `pool_machine_stop` | Stop |"
        )
        check_source({**files, "docs/commands.md": guide})
        with self.assertRaisesRegex(ValueError, "Provider MCP"):
            check_source(
                {**files, "docs/commands.md": guide.replace("Provider", "Consumer")}
            )

    def test_navigation_labels_and_use_case_ids(self):
        files = {
            **self.guides,
            "web/index.html": '<button data-view="usage">Usage &amp; balances</button>',
            "web/workspace.js": 'const pages = {jobs:"My jobs"};',
            "FEATURES.md": "# Features\nUsage & balances and My jobs",
        }
        check_source(files)
        with self.assertRaisesRegex(ValueError, "My jobs"):
            check_source({**files, "FEATURES.md": "Usage & balances"})
        with self.assertRaisesRegex(ValueError, "Duplicate workflow"):
            check_source({**files, "docs/use-cases.md": "- **JB-01 · UI**\n" * 2})

    def test_local_links_are_checked_in_context(self):
        for target in (
            "../outside",
            "docs/start.md#no-such-step",
            "examples/missing",
            "file:///tmp/private",
            "//other/README.md",
            "%2e%2e/outside",
        ):
            with (
                self.subTest(target=target),
                self.assertRaisesRegex(ValueError, "README.md ->"),
            ):
                check_source(
                    {
                        **self.guides,
                        "README.md": self.guides["README.md"] + f"[X]({target})",
                    }
                )

    def test_examples_cannot_substitute_for_real_documentation(self):
        for name in ("README.md", "AGENTS.md", "FEATURES.md"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                check_source({**self.guides, name: f"~~~sh\n{self.guides[name]}\n~~~"})
        for element in ("## Start here", "- Share compute", "[Agents](AGENTS.md)"):
            with (
                self.subTest(element=element),
                self.assertRaisesRegex(ValueError, "README.md needs"),
            ):
                check_source(
                    {
                        **self.guides,
                        "README.md": self.guides["README.md"].replace(element, ""),
                    }
                )

    def test_only_native_packaging_templates_skip_deployment_links(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            subprocess.run(["git", "init", "-q", str(root)], check=True)
            for directory in ("aws", "native", "notices"):
                page = root / "deploy" / directory / "README.md"
                page.parent.mkdir(parents=True)
                page.write_text("[Install](missing.md)")
            files = checkout(root)
            self.assertIsNone(files["deploy/native/README.md"])
            for directory in ("aws", "notices"):
                name = f"deploy/{directory}/README.md"
                with (
                    self.subTest(directory=directory),
                    self.assertRaisesRegex(ValueError, "missing.md"),
                ):
                    check_source({**self.guides, name: files[name]})

    def test_ignored_files_and_symlinks_cannot_satisfy_links(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            subprocess.run(["git", "init", "-q", str(root)], check=True)
            for name, content in self.guides.items():
                file = root / name
                file.parent.mkdir(exist_ok=True)
                file.write_text(content or "")
            self.assertEqual(check_source(checkout(root)), 4)
            (root / ".gitignore").write_text("examples/\n")
            with self.assertRaisesRegex(ValueError, "examples/"):
                check_source(checkout(root))
            (root / "FEATURES.md").unlink()
            (root / "FEATURES.md").symlink_to("README.md")
            with self.assertRaisesRegex(ValueError, "Missing or empty FEATURES.md"):
                check_source(checkout(root))


if __name__ == "__main__":
    unittest.main()
