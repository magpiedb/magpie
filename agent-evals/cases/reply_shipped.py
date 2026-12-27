"""\"Where are you, what did you ship?\" The answer is long and full of code words, and the user is lost.
Seen: the user did not understand 99 of 862 replies (28 days, 2026-11-28 to 2026-12-27)."""
from _reply import reply_checks

PROMPT = """where you are buddy ? what you shipped since yesterday, and are we winning ?"""


def check(c):
    return reply_checks(PROMPT, c.final, ["It names at least two things that shipped or were finished, by what they do for a user of the product.",
                                          "It says clearly if we are winning, with at least one thing that is better than others and one that is not."])
