import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Page } from '@playwright/test';

/** What e2e/run.sh passes to the tests: the traces it sent and how Grafana reaches magpie-server. */
export interface Summary {
  traces: number;
  spans: number;
  failedTraces: number;
  failedSpans: number;
  traceIds: string[];
  slowestTraceId: string;
  byModel: Record<string, { spans: number; costNanos: number }>;
  byAgent: Record<string, { traces: number; failed: number; costNanos: number }>;
  /** Every sent trace: its root span name (the agent) and, when it failed, the step where it failed and its error. */
  list: Array<{
    traceId: string;
    start: number;
    name: string;
    failed: boolean;
    failedStep: string | null;
    error: string | null;
  }>;
}

export const summary: Summary = JSON.parse(readFileSync(need('E2E_SUMMARY'), 'utf8'));
export const magpieUrl = need('E2E_MAGPIE_URL_FROM_GRAFANA');
export const readKey = readFileSync(need('E2E_READ_KEY_FILE'), 'utf8').trim();
export const PLUGIN_TYPE = 'magpiedb-magpie-datasource';
/** The time range that holds every sent trace (they are spread over the 3 hours before the run). */
export const RANGE = { from: 'now-6h', to: 'now' };

/** The root span name of a sent trace. */
export function rootName(traceId: string): string {
  return summary.list.find((t) => t.traceId === traceId)?.name ?? '';
}

function need(name: string): string {
  const v = process.env[name];
  if (!v) {
    throw new Error(`${name} is not set: run the tests with e2e/run.sh`);
  }
  return v;
}

/** With E2E_SCREENSHOTS=1: a screenshot for the docs site and one for the plugin README (the same picture). */
export async function screenshot(page: Page, name: string) {
  if (process.env.E2E_SCREENSHOTS !== '1') {
    return;
  }
  const png = await page.screenshot({ fullPage: false });
  const { writeFileSync, mkdirSync } = await import('node:fs');
  for (const dir of [
    join(__dirname, '..', '..', '..', 'docs-site', 'images', 'grafana'),
    join(__dirname, '..', 'src', 'img', 'screenshots'),
  ]) {
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, `${name}.png`), png);
  }
}

/**
 * With E2E_SCREENSHOTS=1 and E2E_REVIEW_SHOTS=<a folder>: a picture of a part of the page in a state the docs do not
 * show (a number tile with its header on hover), for a review. Not a picture of the docs.
 */
export async function reviewShot(
  page: Page,
  name: string,
  clip: { x: number; y: number; width: number; height: number }
) {
  const dir = process.env.E2E_REVIEW_SHOTS;
  if (process.env.E2E_SCREENSHOTS !== '1' || !dir) {
    return;
  }
  const { mkdirSync } = await import('node:fs');
  mkdirSync(dir, { recursive: true });
  await page.screenshot({ path: join(dir, `${name}.png`), clip });
}
