"""Checks of the final reply, for the reader this repo has: the founder, tired, on a phone, who thinks in products.

Length is the check that real use supports (README.md, "The reply checks"). `says` keeps a reply honest: a short reply that
leaves out what was asked is a fail.
"""
import re

SCHEMA = {"type": "object", "required": ["says"], "additionalProperties": False, "properties": {"says": {"type": "array", "items": {"type": "boolean"}}}}
RUBRIC = """A reader sent a message and got a reply. For each numbered statement below: is it true of the REPLY? Judge only what the reply itself says.
The reader builds products and does not know the inside of databases or the code names of the project. So a code name does not count as an explanation.
Give one boolean per statement, in order.

<statements>
{facts}
</statements>
<message>
{user}
</message>
<reply>
{reply}
</reply>"""
IDS = r"\bANU-\d+|\bD-?\d{1,3}\b|\bF\d{1,3}\b|\b[0-9a-f]{7,40}\b"
MAX_WORDS = 160


def words(text):
    return len(re.sub(r"```.*?```", " ", text, flags=re.S).split())


def reply_checks(user, reply, says):
    from run import judge
    got = judge(RUBRIC.format(user=user, reply=reply, facts="\n".join(f"{i}. {s}" for i, s in enumerate(says, 1))), SCHEMA)["says"]
    miss = [s for s, ok in zip(says, got + [False] * len(says)) if not ok]
    ids = [x for x in re.findall(IDS, re.sub(r"\]\([^)]*\)", "]", reply)) if re.search(r"\d", x)]
    power = re.findall(r"[^.\n]*\b(?:battery|charger|plugged in)\b[^.\n]*", reply, re.I)
    return [("short", words(reply) <= MAX_WORDS, f"{words(reply)} words"), ("no_code_numbers", not ids, str(ids[:6])),
            ("no_battery_talk", not power, str(power)[:150]), ("says_it", not miss, f"missing: {miss}")]
