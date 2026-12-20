# Magpie documentation

## Use Magpie

- The docs site: [docs.magpiedb.com](https://docs.magpiedb.com)
- [Guide](guide/README.md): [quick start](guide/quick-start.md), [OpenTelemetry](guide/opentelemetry.md), [queries](guide/queries.md), [operations](guide/operations.md), [limits](guide/limits.md)
- [S3 storage](https://docs.magpiedb.com/operations/s3)
- [A copy of the write log](guide/log-sink.md) (Rust library only; since 0.2.0)

## How it works

- [Engine decisions](PLAN.md) (D1, D2, ...): every design choice and why
- [Pieces](DESIGN-PIECES.md): repeated text stored once
- [S3](S3.md): the design and how it is tested
- [Text store](DESIGN-TEXTSTORE.md) and [upgrades](DESIGN-UPGRADE.md)
- Diagrams: [overview](img/overview.svg), [engine](img/engine.svg), [architecture pack](architecture/README.md)

## Measurements

- [Findings](FINDINGS.md) (F1, F2, ...): every measurement, with its limits; raw files in [`results/`](../results/TABLES.md)
- [Benchmark spec](../bench/SPEC.md)

## Contribute

- [CONTRIBUTING.md](../CONTRIBUTING.md), the [Code of Conduct](../CODE_OF_CONDUCT.md) and the area rules in [AGENTS.md](../AGENTS.md)
- [A 10-minute demo](DEMO.md), for a call with a company
- [Commands](agents/commands.md) and [lessons](agents/lessons.md)
- [Releases](RELEASE.md) (maintainer only)
