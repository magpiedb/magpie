# A plain app that calls the OpenAI SDK: no tracing code. Run with `opentelemetry-instrument python app_openai.py`.
import os

from openai import OpenAI

client = OpenAI()  # OPENAI_API_KEY, OPENAI_BASE_URL
answer = client.chat.completions.create(
    model="gpt-4o-mini",
    messages=[
        {"role": "system", "content": "Be brief."},
        {"role": "user", "content": os.environ["PROMPT"]},
    ],
)
print(answer.choices[0].message.content)
