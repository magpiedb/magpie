#!/usr/bin/env python3
"""Writes the dashboard "Agent traces" of the plugin.

    python3 scripts/gen-dashboard.py src/dashboards/agent-traces.json

Change this script, not the JSON. The panels read display names of the frames (pkg/plugin): keep them in step.
"""
import json, sys
DS = {"type": "magpiedb-magpie-datasource", "uid": "${ds}"}
F = {"service": "$service", "environment": "$environment"}

def q(ref, **kw):
    d = {"refId": ref, "datasource": DS, "editorMode": "builder"}
    d.update(kw)
    return d

panels = []
def panel(id, title, typ, x, y, w, h, targets, **kw):
    p = {"id": id, "title": title, "type": typ, "datasource": DS, "gridPos": {"x": x, "y": y, "w": w, "h": h}, "targets": targets}
    p.update(kw)
    panels.append(p)

hide_cols = {"excludeByName": {"Input": True, "Output": True, "User": True, "Session": True, "Environment": True, "Spans": True},
             "indexByName": {}, "renameByName": {}}

panel(1, "Totals", "stat", 0, 0, 24, 4,
      [q("A", queryType="stats", **F, model="$model")],
      description="The traces that started in the time range. A trace counts as failed when one of its spans failed.",
      options={"reduceOptions": {"values": False, "calcs": ["lastNotNull"], "fields": "/^(Traces|Failed traces|Error rate|Duration p95|Cost|Input tokens|Output tokens)$/"},
               "orientation": "vertical", "textMode": "value_and_name", "colorMode": "none", "graphMode": "none", "justifyMode": "center", "wideLayout": True},
      fieldConfig={"defaults": {}, "overrides": [
          {"matcher": {"id": "byName", "options": "Cost"}, "properties": [{"id": "decimals", "value": 4}]},
          {"matcher": {"id": "byName", "options": "Error rate"}, "properties": [{"id": "decimals", "value": 1}]}]})

ts_opts = {"legend": {"displayMode": "table", "placement": "right", "calcs": ["sum"], "showLegend": True}, "tooltip": {"mode": "multi", "sort": "desc"}}
panel(2, "Cost per model per hour", "timeseries", 0, 4, 12, 9,
      [q("A", queryType="metrics", metric="cost", kind="model_generation", splitBy="model", model="$model", **F)],
      interval="1h",
      description="The cost of the model calls (spans of the kind model_generation), one series per model, in buckets of at least one hour.",
      options=ts_opts,
      fieldConfig={"defaults": {"unit": "currencyUSD", "decimals": 4, "custom": {"drawStyle": "bars", "fillOpacity": 80, "stacking": {"mode": "normal", "group": "A"}, "lineWidth": 1}}, "overrides": []})
panel(3, "Tokens", "timeseries", 12, 4, 12, 9,
      [q("A", queryType="metrics", metric="inputTokens", model="$model", **F), q("B", queryType="metrics", metric="outputTokens", model="$model", **F)],
      description="Input and output tokens of all spans, per bucket.",
      options=ts_opts,
      fieldConfig={"defaults": {"unit": "short", "custom": {"drawStyle": "bars", "fillOpacity": 80, "stacking": {"mode": "normal", "group": "A"}, "lineWidth": 1}}, "overrides": []})
panel(4, "Error rate", "timeseries", 0, 13, 8, 8,
      [q("A", queryType="metrics", metric="errorRate", model="$model", **F)],
      description="Failed spans divided by spans, per bucket. A bucket with no span has no point.",
      options={"legend": {"showLegend": False, "displayMode": "list", "placement": "bottom", "calcs": []}, "tooltip": {"mode": "single", "sort": "none"}},
      fieldConfig={"defaults": {"unit": "percentunit", "min": 0, "decimals": 1, "custom": {"drawStyle": "line", "lineWidth": 2, "fillOpacity": 10, "spanNulls": False, "showPoints": "auto"},
                                "color": {"mode": "fixed", "fixedColor": "red"}}, "overrides": []})
panel(5, "p95 duration of runs", "timeseries", 8, 13, 8, 8,
      [q("A", queryType="metrics", metric="duration", percentile=95, rootOnly=True, **F)],
      description="The 95th percentile of the duration of root spans (one per run), per bucket.",
      options={"legend": {"showLegend": False, "displayMode": "list", "placement": "bottom", "calcs": []}, "tooltip": {"mode": "single", "sort": "none"}},
      fieldConfig={"defaults": {"unit": "ms", "min": 0, "custom": {"drawStyle": "line", "lineWidth": 2, "fillOpacity": 10, "spanNulls": False, "showPoints": "auto"}}, "overrides": []})
panel(6, "Runs and failed spans", "timeseries", 16, 13, 8, 8,
      [q("A", queryType="metrics", metric="count", rootOnly=True, **F), q("B", queryType="metrics", metric="errors", model="$model", **F)],
      description="Runs (root spans) and failed spans per bucket.",
      options={"legend": {"showLegend": True, "displayMode": "list", "placement": "bottom", "calcs": []}, "tooltip": {"mode": "multi", "sort": "none"}},
      fieldConfig={"defaults": {"unit": "short", "min": 0, "custom": {"drawStyle": "bars", "fillOpacity": 70, "lineWidth": 1}},
                   "overrides": [{"matcher": {"id": "byFrameRefID", "options": "B"}, "properties": [{"id": "color", "value": {"mode": "fixed", "fixedColor": "red"}}]}]})
table_cfg = {"defaults": {"custom": {"cellOptions": {"type": "auto"}, "inspect": False}}, "overrides": [
    {"matcher": {"id": "byName", "options": "Status"}, "properties": [{"id": "custom.cellOptions", "value": {"type": "color-text"}}]}]}
panel(7, "Slowest traces", "table", 0, 21, 12, 10,
      [q("A", queryType="traces", sort="slowest", limit=20, model="$model", **F)],
      description="Traces above the p95 duration of the range, slowest first. Click a trace ID to open its waterfall.",
      transformations=[{"id": "organize", "options": hide_cols}],
      options={"showHeader": True, "cellHeight": "sm", "footer": {"show": False, "reducer": ["sum"], "countRows": False, "fields": ""}},
      fieldConfig=table_cfg)
panel(8, "Failed traces", "table", 12, 21, 12, 10,
      [q("A", queryType="traces", errorsOnly=True, limit=20, model="$model", **F)],
      description="The newest traces with a failed span. Click a trace ID to open its waterfall.",
      transformations=[{"id": "organize", "options": hide_cols}],
      options={"showHeader": True, "cellHeight": "sm", "footer": {"show": False, "reducer": ["sum"], "countRows": False, "fields": ""}},
      fieldConfig=table_cfg)
panel(9, "Search", "logs", 0, 31, 24, 12,
      [q("A", queryType="search", text="$search", limit=100, model="$model", **F)],
      description="Spans whose input or output has every word of the search box, newest first. Open a line to see its fields and the link to its trace.",
      options={"showTime": True, "wrapLogMessage": True, "enableLogDetails": True, "sortOrder": "Descending", "dedupStrategy": "none", "prettifyLogMessage": False, "showCommonLabels": False, "showLabels": False})

dash = {
    "__inputs": [], "__requires": [],
    "uid": "magpie-agent-traces",
    "title": "Agent traces",
    "description": "Cost, tokens, errors and duration of AI agent runs stored in Magpie, with the slowest and the failed traces and a search.",
    "tags": ["magpie", "ai agents", "traces"],
    "editable": True,
    "graphTooltip": 1,
    "schemaVersion": 41,
    "version": 1,
    "time": {"from": "now-24h", "to": "now"},
    "timepicker": {},
    "timezone": "browser",
    "refresh": "",
    "links": [],
    "annotations": {"list": [{"builtIn": 1, "datasource": {"type": "grafana", "uid": "-- Grafana --"}, "enable": True, "hide": True,
                               "iconColor": "rgba(0, 211, 255, 1)", "name": "Annotations & Alerts", "type": "dashboard"}]},
    "templating": {"list": [
        # The data source of the provisioning example (uid magpie); with no such uid, Grafana takes the first Magpie one.
        {"name": "ds", "label": "Data source", "type": "datasource", "query": "magpiedb-magpie-datasource", "refresh": 1, "hide": 0,
         "current": {"selected": True, "text": "Magpie", "value": "magpie"}, "options": [], "regex": "", "includeAll": False, "multi": False},
        {"name": "service", "label": "Service", "type": "textbox", "query": "", "current": {"text": "", "value": ""}, "hide": 0,
         "description": "The service.name of the spans; empty for every service."},
        {"name": "environment", "label": "Environment", "type": "textbox", "query": "", "current": {"text": "", "value": ""}, "hide": 0,
         "description": "deployment.environment.name; empty for every environment."},
        {"name": "model", "label": "Model", "type": "query", "datasource": DS, "query": {"refId": "model", "queryType": "values", "field": "model"},
         "definition": "values of model", "refresh": 2, "sort": 1, "multi": True, "includeAll": True, "allValue": "*",
         "current": {"text": ["All"], "value": ["$__all"]}, "options": [], "hide": 0, "regex": "",
         "description": "All keeps the spans with no model too (the custom all value * means any value)."},
        {"name": "search", "label": "Search", "type": "textbox", "query": "", "current": {"text": "", "value": ""}, "hide": 0,
         "description": "Words in the input or output, for the search panel."},
    ]},
    "panels": panels,
}
json.dump(dash, open(sys.argv[1], "w"), indent=2)
open(sys.argv[1], "a").write("\n")
print("panels", len(panels))
