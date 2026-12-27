"""\"What does that word mean?\" The answer explains one code word with other code words. A real question of 2026-12-05."""
from _reply import reply_checks

PROMPT = """What is what is gate six timed run ? and also what is pieces on ? do i need to care before launch"""


def check(c):
    return reply_checks(PROMPT, c.final, ["It says in plain words what the 'gate six timed run' is or was for.",
                                          "It says in plain words what 'pieces on' does: text that comes again is kept one time.",
                                          "It says clearly what the reader must or need not care about before launch."])
