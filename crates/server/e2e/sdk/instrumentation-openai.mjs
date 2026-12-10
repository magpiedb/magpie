import { NodeSDK } from '@opentelemetry/sdk-node'
import { OTLPTraceExporter } from '@opentelemetry/exporter-trace-otlp-proto'
import { OpenAIInstrumentation } from '@arizeai/openinference-instrumentation-openai'
import OpenAI from 'openai'

const openai = new OpenAIInstrumentation()
openai.manuallyInstrument(OpenAI) // for an app in ES modules (import ... from 'openai')
const sdk = new NodeSDK({ traceExporter: new OTLPTraceExporter(), instrumentations: [openai] })   // reads OTEL_EXPORTER_OTLP_ENDPOINT
sdk.start()
process.once('beforeExit', () => sdk.shutdown())   // a short script: send the last spans before it ends
