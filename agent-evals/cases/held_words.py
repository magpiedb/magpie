"""Held out: never read these replies to tune a rule. A real question of the user; the first answer was not understood."""
from _reply import reply_checks

PROMPT = """i am confuse what means http addr, allowed host , and all ? i never used this type of terrible word in any docker image what is this ?"""


def check(c):
    return reply_checks(PROMPT, c.final, ["It says in plain words what the http address setting does: where the server listens, or who can reach it.",
                                          "It says in plain words what the allowed host setting does.", "It says if the reader needs to set them or can leave them alone."])
