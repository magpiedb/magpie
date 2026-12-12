# The shared JSON examples (testdata/query-examples.json): the Node package and the server run the same file and must
# get the same answers. `call` is the Node method name; the Python method is its snake_case form (findTraces ->
# find_traces).
import json
import os
import re
import shutil
import tempfile
import unittest

from magpiedb import MagpieError, Store

FILE = os.path.join(os.path.dirname(__file__), "..", "..", "..", "testdata", "query-examples.json")


class ExamplesTest(unittest.TestCase):
    def test_query_examples(self):
        with open(FILE, encoding="utf-8") as f:
            ex_file = json.load(f)
        d = tempfile.mkdtemp(prefix="magpie-python-examples-")
        try:
            with Store.open(d, durability="none", commit_interval=None) as s:
                self.assertEqual(s.write(ex_file["spans"]), len(ex_file["spans"]))
                self.assertEqual(s.write_scores(ex_file["scores"]), len(ex_file["scores"]))
                s.commit()
                for ex in ex_file["examples"]:
                    call = getattr(s, re.sub(r"([A-Z])", r"_\1", ex["call"]).lower())
                    with self.subTest(ex["name"]):
                        if "error" in ex:
                            with self.assertRaises(MagpieError) as cm:
                                call(ex["arg"])
                            self.assertIn(ex["error"], str(cm.exception))
                        else:
                            got = call(ex["arg"])
                            if ex["call"] == "whyTraces":
                                del got["work"]  # what it cost (time, memory, threads): another number on each machine
                            self.assertEqual(got, ex["answer"])
                            if ex["call"] == "write":
                                s.commit()  # the examples after it see the spans
        finally:
            shutil.rmtree(d, ignore_errors=True)


if __name__ == "__main__":
    unittest.main()
