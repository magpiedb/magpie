import { NodeSDK } from '@opentelemetry/sdk-node'
import { OTLPTraceExporter } from '@opentelemetry/exporter-trace-otlp-proto'
import { AnthropicInstrumentation } from '@arizeai/openinference-instrumentation-anthropic'
import Anthropic from '@anthropic-ai/sdk'

const anthropic = new AnthropicInstrumentation()
anthropic.manuallyInstrument(Anthropic) // for an app in ES modules (import ... from '@anthropic-ai/sdk')
const sdk = new NodeSDK({ traceExporter: new OTLPTraceExporter(), instrumentations: [anthropic] })   // reads OTEL_EXPORTER_OTLP_ENDPOINT
sdk.start()
process.once('beforeExit', () => sdk.shutdown())   // a short script: send the last spans before it ends
