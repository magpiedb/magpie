// A plain app that calls the Anthropic SDK: no tracing code. Run with `node --import ./instrumentation-anthropic.mjs app_anthropic.mjs`.
import Anthropic from '@anthropic-ai/sdk'

const client = new Anthropic() // ANTHROPIC_API_KEY, ANTHROPIC_BASE_URL
const answer = await client.messages.create({
  model: 'claude-sonnet-4-5',
  max_tokens: 200,
  system: 'Be brief.',
  messages: [{ role: 'user', content: process.env.PROMPT }],
})
console.log(answer.content[0].text)
