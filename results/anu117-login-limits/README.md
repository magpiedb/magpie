# ANU-117: limits of the MCP login per caller

Linux VM (Cursor cloud agent), 2026-12-20. No timings: these are answer checks. No data set text: every address is from the documentation ranges (RFC 5737, RFC 3849).

| File | What |
|---|---|
| `before-the-fix.txt` | The four new tests on the server code before the fix: each failed. |
| `planted-bugs.txt` | Six bugs planted one at a time in the fixed code, and the tests that failed for each. One was missed at first; the tests were made stronger. |

The test run of the fixed code is in `docs/FINDINGS.md`, F183.
