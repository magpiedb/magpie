"""Held out: never read these replies to tune a rule. A real question of the user; the first answer was not understood."""
from _reply import reply_checks

PROMPT = """Can I launch today ! I mean in our product anything slop , or it is good to launch I am not launching from a long time lol"""
TIMEOUT = 900


def check(c):
    return reply_checks(PROMPT, c.final, ["It gives a clear answer: launch now, or not yet.", "It names the main thing that is weak or not done, by what a user of the product would feel."])
