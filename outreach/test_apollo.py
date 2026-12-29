"""Tests for apollo.py against a local stand-in for Apollo's API: python -m unittest outreach/test_apollo.py"""
import io
import json
import os
import sys
import threading
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

sys.path.insert(0, str(Path(__file__).resolve().parent))
import apollo  # noqa: E402

SEEN = []


class FakeApollo(BaseHTTPRequestHandler):
    def do_POST(self):
        url = urlparse(self.path)
        q = parse_qs(url.query)
        SEEN.append((url.path, q, self.headers.get("x-api-key")))
        if self.headers.get("x-api-key") != "test-key":
            return self._send(401, {"error": "Invalid access credentials."})
        if url.path.endswith("/mixed_people/api_search"):
            return self._send(200, {"total_entries": 2, "people": [
                {"id": "p1", "first_name": "Sam", "last_name_obfuscated": "Ri***s", "title": "University Recruiter",
                 "has_email": True, "organization": {"name": "Acme"}},
                {"id": "p2", "first_name": "Lee", "last_name_obfuscated": "Ch***n", "title": "Engineering Manager",
                 "has_email": False, "organization": {"name": "Acme"}}]})
        if url.path.endswith("/people/match"):
            return self._send(200, {"person": {"id": q["id"][0], "first_name": "Sam", "last_name": "Rivers",
                                               "name": "Sam Rivers", "title": "University Recruiter",
                                               "email": "sam@acme.example", "email_status": "verified",
                                               "linkedin_url": "https://linkedin.com/in/sam-example",
                                               "organization": {"name": "Acme"}}})
        self._send(404, {"error": "no"})

    def _send(self, code, body):
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *a):
        pass


class ApolloTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = HTTPServer(("127.0.0.1", 0), FakeApollo)
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()
        apollo.API = f"http://127.0.0.1:{cls.server.server_port}/api/v1"
        os.environ["APOLLO_API_KEY"] = "test-key"

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()

    def setUp(self):
        SEEN.clear()

    def test_search_filters_by_domain_and_titles(self):
        out = apollo.search("https://www.Acme.example/careers", ["recruiter", "engineering manager"])
        path, q, _ = SEEN[0]
        self.assertTrue(path.endswith("/mixed_people/api_search"))
        self.assertEqual(q["q_organization_domains_list[]"], ["acme.example"])
        self.assertEqual(q["person_titles[]"], ["recruiter", "engineering manager"])
        self.assertEqual([p["id"] for p in out["people"]], ["p1", "p2"])
        self.assertEqual(out["people"][0]["last_name"], "Ri***s")
        self.assertNotIn("email", out["people"][0])          # search never returns contact details

    def test_reveal_returns_contact_details(self):
        p = apollo.reveal("p1")
        self.assertEqual((p["name"], p["email"], p["email_status"]), ("Sam Rivers", "sam@acme.example", "verified"))
        self.assertEqual(SEEN[0][1]["reveal_personal_emails"], ["false"])   # work email only

    def test_bad_key_and_bad_domain_give_plain_errors(self):
        os.environ["APOLLO_API_KEY"] = "wrong"
        try:
            with self.assertRaisesRegex(apollo.ApolloError, "didn't accept the API key"):
                apollo.search("acme.example")
        finally:
            os.environ["APOLLO_API_KEY"] = "test-key"
        with self.assertRaisesRegex(apollo.ApolloError, "company domain"):
            apollo.search("not a domain")

    def test_command_line_reads_and_writes_json(self):
        sys.stdin, out = io.StringIO(json.dumps({"domain": "acme.example"})), io.StringIO()
        real = sys.stdout
        sys.stdout = out
        try:
            self.assertEqual(apollo.main(["apollo.py", "search"]), 0)
        finally:
            sys.stdout, sys.stdin = real, sys.__stdin__
        self.assertEqual(json.loads(out.getvalue())["total"], 2)


if __name__ == "__main__":
    unittest.main()
