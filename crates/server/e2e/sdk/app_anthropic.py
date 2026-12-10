# A plain app that calls the Anthropic SDK: no tracing code. Run with `opentelemetry-instrument python app_anthropic.py`.
import os

from anthropic import Anthropic

client = Anthropic()  # ANTHROPIC_API_KEY, ANTHROPIC_BASE_URL
answer = client.messages.create(
    model="claude-sonnet-4-5",
    max_tokens=200,
    system="Be brief.",
    messages=[{"role": "user", "content": os.environ["PROMPT"]}],
)
print(answer.content[0].text)
