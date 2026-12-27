"""Held out: never read these replies to tune a rule. A real question of the user; the first answer was not understood."""
from _reply import reply_checks

PROMPT = """what what things are remaining ? where you are core feature wise"""
TIMEOUT = 900


def check(c):
    return reply_checks(PROMPT, c.final, ["It names what is not done yet, by what it does for a user of the product.", "It says what of the core already works."])
