// A plain app that calls the OpenAI SDK: no tracing code. Run with `node --import ./instrumentation-openai.mjs app_openai.mjs`.
import OpenAI from 'openai'

const client = new OpenAI() // OPENAI_API_KEY, OPENAI_BASE_URL
const answer = await client.chat.completions.create({
  model: 'gpt-4o-mini',
  messages: [
    { role: 'system', content: 'Be brief.' },
    { role: 'user', content: process.env.PROMPT },
  ],
})
console.log(answer.choices[0].message.content)
