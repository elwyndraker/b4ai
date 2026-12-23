"""End-to-end tests: the SDK drives the real `b4ai` program and a real browser.

Run from sdk/python:  python -m unittest discover -s tests
Uses $B4AI_BIN, else target/release/b4ai or target/debug/b4ai in this repository.
Skipped when neither the program nor a browser can be found.
"""

import functools
import http.server
import os
import pathlib
import sys
import tempfile
import threading
import time
import unittest

HERE = pathlib.Path(__file__).resolve()
REPO = HERE.parents[3]
sys.path.insert(0, str(HERE.parents[1] / "src"))

from b4ai import Browser, BrowserError  # noqa: E402


def ab_binary():
    if os.environ.get("B4AI_BIN"):
        return os.environ["B4AI_BIN"]
    for build in ("release", "debug"):
        candidate = REPO / "target" / build / "b4ai"
        if candidate.is_file():
            return str(candidate)
    return None


def serve_fixtures():
    handler = functools.partial(QuietHandler, directory=str(REPO / "tests" / "fixtures"))
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


class QuietHandler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


BIN = ab_binary()


@unittest.skipUnless(BIN, "b4ai is not built (cargo build --release) and B4AI_BIN is not set")
class BrowserTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = serve_fixtures()
        cls.base = f"http://127.0.0.1:{cls.server.server_address[1]}"
        # Keep the user's own policy, log and wallet out of the tests.
        cls.tmp = tempfile.TemporaryDirectory()
        cls.env = {"B4AI_CONFIG_DIR": cls.tmp.name, "B4AI_DATA_DIR": cls.tmp.name}

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()
        cls.tmp.cleanup()

    def browser(self, **kw):
        kw.setdefault("args", ["--no-log", "--no-wallet", "--no-block"])
        try:
            return Browser(binary=BIN, env=self.env, **kw)
        except BrowserError as e:
            self.skipTest(f"could not start b4ai: {e}")

    def test_auto_batch_and_conditions(self):
        with self.browser() as b:
            self.assertIn("auto: act", b.goto(f"{self.base}/steps.html", mode="auto"))
            result = b.batch([{"type": "type", "id": 1, "text": "Luna"}, {"type": "click", "id": 2}])
            self.assertIn("batch completed 2 steps", result)
            self.assertIn("auto: act", result)
            b.wait_for("enabled", "#next")
            b.wait_for("visible", "#result")
            b.wait_for("hidden", "#spinner")
            b.wait_for("text", "Hello Luna")
            b.wait_for("url", "steps.html")
            with self.assertRaisesRegex(BrowserError, "timed out"):
                b.wait_for("visible", "#missing", 150)
            with self.assertRaisesRegex(BrowserError, "invalid CSS"):
                b.wait_for("visible", "[")
            self.assertIn("Hello Luna", b.snapshot("full"))
            self.assertIn("auto: extract", b.goto(f"{self.base}/extract.html", "auto"))

    def test_batch_stops_before_approval_and_on_navigation(self):
        asked = []
        def never(prompt):
            asked.append(prompt)
            return False
        with self.browser(approve=never) as b:
            b.goto(f"{self.base}/safety.html")
            with self.assertRaisesRegex(BrowserError, "approval required"):
                b.batch([{"type": "click", "id": 4}])
            self.assertEqual(asked, [])
            self.assertNotIn("Account deleted", b.snapshot())
            b.goto(f"{self.base}/steps.html")
            with self.assertRaisesRegex(BrowserError, "before step 2"):
                b.batch([{"type": "click", "id": 4}, {"type": "click", "id": 2}])
            self.assertIn("#new", b.snapshot())
            with self.assertRaisesRegex(BrowserError, "target changed"):
                b.batch([{"type": "click", "id": 6}, {"type": "click", "id": 2}])
            b.snapshot()
            with self.assertRaisesRegex(BrowserError, "before step 2"):
                b.batch([{"type": "click", "id": 5}, {"type": "click", "id": 2}])

    def test_browse_and_act(self):
        with self.browser() as b:
            page = b.goto(f"{self.base}/shop.html")
            if "no browser found" in page:
                self.skipTest("no browser installed")
            self.assertIn("[1] button Add to cart", page)
            self.assertIn("<untrusted_page_content>", page)
            out = b.click(1)
            self.assertIn("Cart: 1 items", out)
            self.assertNotIn("Place order", out, "after an action only the changes come back")
            act = b.snapshot("act")
            self.assertIn("## Checkout", act)
            self.assertNotIn("Welcome to the shop", act)
            self.assertTrue(b.screenshot().startswith(b"\xff\xd8"), "a JPEG")
            self.assertTrue(b.screenshot(device="phone").startswith(b"\xff\xd8"))
            pages = b.full_page_screenshots(width=500, max_screens=2)
            self.assertTrue(1 <= len(pages) <= 2 and all(p.startswith(b"\xff\xd8") for p in pages))
            with self.assertRaises(BrowserError) as e:
                b.click(999)
            self.assertIn("no longer on the page", str(e.exception))

    def test_approval_time_is_separate_from_action_timeout(self):
        def decline(_):
            time.sleep(0.8)
            return False

        with self.browser(approve=decline) as b:
            b.goto(f"{self.base}/safety.html")
            b._timeout = 0.5
            with self.assertRaisesRegex(BrowserError, "the user said no"):
                b.click(4)

    def test_approvals_reach_the_callback(self):
        asked = []

        def approve(req):
            asked.append(req.message)
            return "password" in req.message  # allow the login, refuse the deletion

        with self.browser(approve=approve) as b:
            page = b.goto(f"{self.base}/safety.html")
            self.assertIn("[card ••••4242]", page)
            self.assertNotIn("4242 4242", page)
            with self.assertRaises(BrowserError) as e:
                b.click(4)  # Delete account
            self.assertIn("the user said no", str(e.exception))
            out = b.type(2, "hunter2")
            self.assertIn("approved by the user", out)
        self.assertTrue(any("Delete account" in q for q in asked), asked)
        self.assertFalse(any("hunter2" in q for q in asked), "typed secrets never appear in questions")

    def test_extract_and_upload(self):
        with self.browser(approve=lambda req: True) as b:
            b.goto(f"{self.base}/extract.html")
            data = b.extract()
            self.assertEqual(data["tables"][0]["headers"], ["Country", "Days", "Price"])
            self.assertEqual([i["title"] for i in data["lists"][0]["items"]], ["Trail Shoe", "Road Racer", "Easy Jogger"])
            self.assertEqual(data["metadata"][0]["name"], "Trail Shoe")
            b.goto(f"{self.base}/upload.html")
            # Not in self.tmp: that is b4AI's own settings folder in these tests.
            files = tempfile.TemporaryDirectory()
            self.addCleanup(files.cleanup)
            path = os.path.join(files.name, "cv.txt")
            with open(path, "w") as f:
                f.write("hello")
            out = b.upload(1, path)
            self.assertIn("chosen: cv.txt (5 bytes)", out)
            key = os.path.join(files.name, "id_ed25519")
            with open(key, "w") as f:
                f.write("secret")
            with self.assertRaises(BrowserError) as e:
                b.upload(1, key)
            self.assertIn("never uploads it", str(e.exception))

    def test_no_approver_means_refused(self):
        with self.browser() as b:
            b.goto(f"{self.base}/safety.html")
            text, is_error = b.tool_result("browser_click", {"id": 4})
            self.assertTrue(is_error)
            self.assertIn("needs a person's approval", text)
            self.assertIn("no way to ask one", text)

    def test_domain_rules(self):
        with self.browser(allow_domains=["127.0.0.1"]) as b:
            b.goto(f"{self.base}/safety.html")
            with self.assertRaises(BrowserError) as e:
                b.goto("https://example.com")
            self.assertIn("not on the allowed list", str(e.exception))

    def test_testing_web_apps(self):
        with self.browser() as b:
            page = b.goto(f"{self.base}/devapp.html")
            self.assertIn("the page reported", page)
            self.assertIn("Uncaught ReferenceError", b.console("error"))
            self.assertNotIn("app started", b.console("error"))
            self.assertIn("/api/user", b.failed_requests())

    def test_tool_definitions_for_llms(self):
        with self.browser() as b:
            self.assertIn("untrusted_page_content", b.instructions)
            names = [t["name"] for t in b.anthropic_tools()]
            self.assertIn("browser_navigate", names)
            claude = b.anthropic_tools(include=["browser_click"])
            self.assertEqual(len(claude), 1)
            self.assertEqual(claude[0]["input_schema"]["required"], ["id"])
            openai = b.openai_tools(include=["browser_click"])
            self.assertEqual(openai[0]["function"]["parameters"]["required"], ["id"])
            text, is_error = b.tool_result("no_such_tool", {})
            self.assertTrue(is_error)
            self.assertIn("unknown tool", text)


class BinaryTest(unittest.TestCase):
    def test_missing_binary_is_explained(self):
        with self.assertRaises(BrowserError) as e:
            Browser(binary="/nonexistent/b4ai")
        self.assertIn("could not start b4AI (/nonexistent/b4ai)", str(e.exception))


if __name__ == "__main__":
    unittest.main()
