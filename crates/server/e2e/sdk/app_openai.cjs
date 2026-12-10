// The app of app_openai.mjs in CommonJS (require): `node --import ./instrumentation-openai.mjs app_openai.cjs`.
const OpenAI = require('openai')

const client = new OpenAI()
client.chat.completions
  .create({ model: 'gpt-4o-mini', messages: [{ role: 'user', content: process.env.PROMPT }] })
  .then((answer) => console.log(answer.choices[0].message.content))
