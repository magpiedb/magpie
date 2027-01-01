"""The types of the package at run time: `from magpiedb import Span` works, and a type is an annotation, on every
Python that the package supports (3.9 and newer). Run it with the oldest and the newest Python."""

import ast
import pathlib
import re
import tempfile
import typing
import unittest

import magpiedb
from magpiedb import Span, SpanRef, Store, TraceQuery, TraceRef, _types

HERE = pathlib.Path(__file__).resolve().parent
PACKAGE = pathlib.Path(magpiedb.__file__).resolve().parent


def names(tree):
    """The names that a module defines at its top."""
    for node in tree.body:
        if isinstance(node, ast.ClassDef):
            yield node.name
        elif isinstance(node, ast.Assign):
            yield from (t.id for t in node.targets if isinstance(t, ast.Name))


class TypesTest(unittest.TestCase):
    def test_every_type_can_be_imported_at_run_time(self):
        made = [n for n in names(ast.parse((PACKAGE / "_types.py").read_text("utf-8"))) if not n.startswith("_")]
        self.assertEqual(sorted(made), sorted(_types.__all__), "a type is not in __all__ of _types.py")
        for name in _types.__all__:
            self.assertIs(getattr(magpiedb, name), getattr(_types, name), name)
        # No type is for a type checker alone, and no type hides a name of the package.
        stub = set(names(ast.parse((PACKAGE / "__init__.pyi").read_text("utf-8"))))
        self.assertEqual(stub, {"__all__", "MagpieError", "Store", "upgrade"})
        self.assertFalse({"Store", "MagpieError", "upgrade", "json", "os"} & set(_types.__all__))
        # `import *` stays small.
        everything = {}
        exec("from magpiedb import *", everything)
        self.assertEqual(set(everything) - {"__builtins__"}, {"Store", "MagpieError", "upgrade"})

    def test_the_types_that_the_docs_import(self):
        repo = HERE.parents[2]
        pages = [HERE.parent / "README.md"]
        if (repo / "docs-site").is_dir():  # not in the sdist
            pages += [repo / "README.md", *(repo / "docs").rglob("*.md"), *(repo / "docs-site").rglob("*.mdx")]
        found = set()
        for page in pages:
            for line in re.findall(r"^\s*from magpiedb import ([\w, ]+)", page.read_text("utf-8"), re.M):
                for name in line.replace(",", " ").split():
                    found.add(name)
                    self.assertTrue(hasattr(magpiedb, name), f"{page}: from magpiedb import {name}")
        self.assertLessEqual({"Store", "Span"}, found)

    def test_each_type_resolves(self):
        dicts = 0
        for name in _types.__all__:
            kind = getattr(magpiedb, name)
            if isinstance(kind, type) and hasattr(kind, "__total__"):
                dicts += 1
                # Every name in it is there, also one that is defined further down.
                self.assertTrue(typing.get_type_hints(kind), name)
        self.assertGreater(dicts, 50)
        # The keys of a span that must be there.
        self.assertEqual(set(_types._SpanRequired.__annotations__), {"traceId", "spanId", "kind", "startedAt"})
        self.assertLess({"traceId", "input", "attributes"}, set(typing.get_type_hints(Span)))
        self.assertLess({"from", "to", "and", "or", "not"}, set(typing.get_type_hints(magpiedb.TraceFilter)))
        self.assertLess({"text", "inputText", "outputText", "errorText"}, set(typing.get_type_hints(magpiedb.Filter)))

    def test_a_type_as_an_annotation(self):
        def step(trace: str, n: int) -> Span:
            made: Span = {"traceId": trace, "spanId": str(n), "kind": "tool_call", "startedAt": n, "input": "refund"}
            return made

        def ids(found: typing.List[TraceRef]) -> typing.List[str]:
            return [t["traceId"] for t in found]

        def first(spans: typing.Sequence[SpanRef]) -> typing.Optional[SpanRef]:
            return spans[0] if spans else None

        # `get_type_hints` reads the annotations as pydantic, FastAPI and dataclasses do.
        self.assertIs(typing.get_type_hints(step)["return"], Span)
        self.assertEqual(typing.get_type_hints(first)["return"], typing.Optional[SpanRef])
        query: TraceQuery = {"anySpan": [{"text": {"words": "refund"}}]}
        with tempfile.TemporaryDirectory() as folder, Store.open(folder) as store:
            # A type can also be called: it makes a dict.
            store.write([step("t1", 1), Span(traceId="t2", spanId="1", kind="agent_run", startedAt=2, input="hello")])
            store.commit()
            self.assertEqual(ids(store.find_traces(query)["traces"]), ["t1"])


if __name__ == "__main__":
    unittest.main()
