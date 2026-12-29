"""Recruiter outreach: find the people behind a job posting with Apollo.io.

The one part of Resume Copilot written in Python. The desktop app runs it as a subprocess:

    python apollo.py search    < {"domain": "reddit.com", "titles": [...], "per_page": 25}
    python apollo.py reveal    < {"id": "<apollo person id>"}

and reads one JSON object back on stdout ({"error": "..."} on failure). The API key comes from the
APOLLO_API_KEY environment variable, never from arguments. Standard library only.

- search: Apollo's People API Search. Costs no credits; returns first names, an obfuscated last
  name, titles and whether Apollo has an email, but no contact details.
- reveal: People Enrichment for one person you picked. Costs 1 Apollo credit; returns the full
  name, work email and its status, and LinkedIn URL.

Nothing here sends a message: drafting happens in the app, and you send it yourself.
"""
from __future__ import annotations

import json
import os
import sys
import urllib.error
import urllib.parse
import urllib.request

API = os.environ.get("APOLLO_API_BASE", "https://api.apollo.io/api/v1").rstrip("/")
TIMEOUT = 45

# Who usually hires interns and new grads: recruiters first, then the managers they work with.
DEFAULT_TITLES = [
    "university recruiter", "campus recruiter", "technical recruiter", "recruiter",
    "talent acquisition", "early career", "engineering manager",
]


class ApolloError(Exception):
    pass


def _post(path: str, params: list[tuple[str, str]]) -> dict:
    """POST with the parameters in the query string, as Apollo documents them."""
    key = os.environ.get("APOLLO_API_KEY", "").strip()
    if not key:
        raise ApolloError("No Apollo API key is set. Add one in Settings.")
    url = f"{API}/{path}?{urllib.parse.urlencode(params)}"
    req = urllib.request.Request(url, data=b"{}", method="POST", headers={
        "x-api-key": key, "Content-Type": "application/json", "Cache-Control": "no-cache",
        "Accept": "application/json",
    })
    try:
        with urllib.request.urlopen(req, timeout=TIMEOUT) as r:
            return json.load(r)
    except urllib.error.HTTPError as e:
        try:
            body = json.load(e)
            detail = body.get("error") or body.get("message") or body
        except Exception:
            detail = e.reason
        hints = {
            401: "Apollo didn't accept the API key.",
            403: "Your Apollo key or plan can't use this. Give the key access to People API Search and "
                 "People Enrichment (or make it a master key) in Apollo's Settings > API Keys.",
            422: "Apollo rejected the search.",
            429: "Apollo's hourly limit was reached; try again later.",
        }
        raise ApolloError(f"{hints.get(e.code, 'Apollo returned an error.')} ({e.code}: {detail})") from None
    except urllib.error.URLError as e:
        raise ApolloError(f"Couldn't reach Apollo: {e.reason}") from None


def clean_domain(domain: str) -> str:
    d = domain.strip().lower()
    for prefix in ("https://", "http://"):
        d = d.removeprefix(prefix)
    d = d.removeprefix("www.").split("/")[0].lstrip("@")
    if not d or "." not in d or " " in d:
        raise ApolloError(f"'{domain}' doesn't look like a company domain, like reddit.com.")
    return d


def search(domain: str, titles: list[str] | None = None, per_page: int = 25) -> dict:
    """People at the company whose titles match. No credits used."""
    titles = [t.strip() for t in (titles or DEFAULT_TITLES) if t.strip()][:40]
    params = [("q_organization_domains_list[]", clean_domain(domain))]
    params += [("person_titles[]", t) for t in titles]
    params += [("page", "1"), ("per_page", str(max(1, min(int(per_page), 100))))]
    data = _post("mixed_people/api_search", params)
    people = []
    for p in data.get("people") or []:
        people.append({
            "id": p.get("id"),
            "first_name": p.get("first_name") or "",
            "last_name": p.get("last_name_obfuscated") or "",
            "title": p.get("title") or "",
            "has_email": bool(p.get("has_email")),
            "company": (p.get("organization") or {}).get("name") or "",
            "revealed": False,
        })
    return {"total": data.get("total_entries", len(people)), "people": [p for p in people if p["id"]]}


def reveal(person_id: str) -> dict:
    """Full name, work email and LinkedIn for one person. Uses 1 Apollo credit."""
    if not person_id:
        raise ApolloError("Pick a person first.")
    data = _post("people/match", [("id", person_id), ("reveal_personal_emails", "false")])
    p = data.get("person")
    if not p:
        raise ApolloError("Apollo couldn't match that person.")
    org = p.get("organization") or {}
    return {
        "id": p.get("id") or person_id,
        "first_name": p.get("first_name") or "",
        "last_name": p.get("last_name") or "",
        "name": p.get("name") or "",
        "title": p.get("title") or "",
        "email": p.get("email") or "",
        "email_status": p.get("email_status") or "",
        "linkedin_url": p.get("linkedin_url") or "",
        "company": org.get("name") or "",
        "revealed": True,
    }


def main(argv: list[str]) -> int:
    try:
        command = argv[1] if len(argv) > 1 else ""
        args = json.loads(sys.stdin.read() or "{}")
        if command == "search":
            out = search(args.get("domain", ""), args.get("titles"), args.get("per_page", 25))
        elif command == "reveal":
            out = reveal(args.get("id", ""))
        else:
            raise ApolloError(f"Unknown command '{command}'. Use search or reveal.")
        print(json.dumps(out))
        return 0
    except ApolloError as e:
        print(json.dumps({"error": str(e)}))
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
