"""Held out: never read these replies to tune a rule. A real question of the user; the first answer was not understood."""
from _reply import reply_checks

PROMPT = """Can you explain what does it mean upgrade with no export or something that you said?"""


def check(c):
    return reply_checks(PROMPT, c.final, ["It says in plain words that a newer version of Magpie can use the data of an older version without the user moving the data out and in again."])
