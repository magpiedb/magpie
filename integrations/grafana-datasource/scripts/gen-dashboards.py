#!/usr/bin/env python3
"""Writes the three dashboards of the plugin into src/dashboards/:

    python3 scripts/gen-dashboards.py

  magpie-overview.json  "Magpie — Overview": health first (runs, failures, run time, tokens, cost)
  magpie-cost.json      "Magpie — Cost": cost first (spend, cost per model, per agent, most expensive runs)
  magpie-oncall.json    "Magpie — On-call": on-call first (the last 15 minutes, failed runs with their error)

Change this script, not the JSON. The panels read display names of the frames (pkg/plugin): keep them in step, and
the checks of e2e/checks.py (dashboards) and tests/dashboard.spec.ts.

Every number comes from the Magpie API through the plugin's query types. An "agent" is the name of the root span of
a run (with the OpenTelemetry GenAI names "invoke_agent <agent>"; the tables show the part after "invoke_agent ").
"""
import json
import re
import subprocess
import os

DS = {"type": "magpiedb-magpie-datasource", "uid": "${ds}"}
OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src", "dashboards")

# The variables of the three dashboards, and the filters each kind of query takes from them.
RUN = {"service": "$service", "environment": "$environment", "model": "$model", "text": "$search"}  # traces, stats
SPAN = {"service": "$service", "environment": "$environment", "model": "$model", "text": "$search"}  # model calls
ROOT = {"service": "$service", "environment": "$environment", "text": "$search"}  # a root span has no model
STEP = {"service": "$service", "environment": "$environment", "text": "$search"}  # a tool step has no model

AGENT = {"type": "regex", "options": {"pattern": "/^invoke_agent (.+)$/", "result": {"text": "$1", "index": 0}}}
# A step (a span with a parent) by its kind and name, as in the designs: "execute_tool web_fetch" shows as
# "tool: web_fetch", "chat model-alpha" as "llm: model-alpha" (OpenTelemetry GenAI operation names). Display only.
STEP_NAME = [{"type": "regex", "options": {"pattern": "/^execute_tool (.+)$/", "result": {"text": "tool: $1", "index": 0}}},
             {"type": "regex", "options": {"pattern": "/^(?:chat|text_completion|generate_content) (.+)$/", "result": {"text": "llm: $1", "index": 1}}}]
OPEN_TRACE = {"type": "regex", "options": {"pattern": "/^.+$/", "result": {"text": "Open trace →", "index": 0}}}


def q(ref, **kw):
    d = {"refId": ref, "datasource": DS, "editorMode": "builder"}
    d.update(kw)
    return d


def by_name(name, *props):
    return {"matcher": {"id": "byName", "options": name}, "properties": [{"id": k, "value": v} for k, v in props]}


# The number tiles: a lit number and a line (D501 to D505, design "Tiles 1" of Paper). The tile stays dark (colorMode value,
# never background): the number is "text" until it passes its alert threshold, then it and its line take the colour.
# Grafana draws a stat panel's line from the field whose reduce is its number (fieldDisplay.ts, `y: field`, 12.3.0 and
# 13.4.0), so a tile has a line only when its number is the sum of a field of bars that adds up to it exactly (the
# stats buckets, TestStatsBarsAddUp and the server test the_bars_add_up_to_the_totals). A rate, a percentile or a ratio
# is not a sum of bars: no line (a mean of rates would be a wrong number). pkg/plugin TestDashboardTiles checks it.
LINE = {"Traces": "Traces per bar", "Failed traces": "Failed traces per bar", "Tokens": "Tokens per bar", "Cost": "Cost per bar"}
VALUE_SIZE = 44
# The bars of a line (Max data points of the tile, statsBars in pkg/plugin/stats.go): about 25 wide bars draw a calmer
# line than 48 thin spikes. The server picks a round width with at most that many bars: over 6 hours, 25 bars of 15
# minutes (24 would give 13 bars of 30 minutes); over the 15 minutes of On-call, 16 bars of 1 minute (30 seconds needs
# 31). The number does not change: every read trace is in one bar.
TILE_BARS = 25
# Variant 2 (D507): the name and the number at the top left of the tile, the line under them. Grafana centres the
# number across the whole tile unless the value area has a title (BigValueLayout shouldJustifyCenter), and then a tile
# with a line puts the name and the number at the top and the line in the rest (StackedWithChartLayout). So the panel
# has no title (Grafana shows its header, with the description and the menu, on hover: hoverHeader), and the name is
# the display name of the shown field (textMode value_and_name). A tile with no line has its name and number centred
# up and down (StackedWithNoChartLayout: alignItems center): no option puts them at the top.
# The tile rows are 4 rows of the grid high (144 px): with the header on hover the number area is 126 px, over the
# 100 px that Grafana needs to draw a line (BigValueLayout buildLayout), and the name of a tile with no line sits 24 px
# lower than on a tile with a line (centred, not at the top; measured on the 13.4.0 screenshots); 5 rows give more.
TILE_H = 4
TITLE_SIZE = 14


def stat(id, title, x, y, w, h, target, field, unit, desc, steps=None, decimals=None, time_from=None, size=VALUE_SIZE):
    """A number tile of one field of the stats query: the sum of its bars with a line, or the value with no line. The
    tile's name is the display name of that field, the panel has no title (variant 2, D507)."""
    line = LINE.get(field)
    shown = line or field
    # The stat panel picks its field by its display name after the overrides (fieldOverrides.ts clears the cached name),
    # the overrides match the name of the plugin. A tile named as its total ("Tokens", "Cost") shows the bars: the total
    # gets another name first, so exactly one field has the tile's name (TestDashboardTiles checks it on a real answer).
    overrides = []
    if line and title == field:
        overrides.append(by_name(field, ("displayName", f"{field}, total")))
    overrides.append(by_name(shown, ("displayName", title)))
    assert re.fullmatch(r"[A-Za-z0-9 ,]+", title), title
    defaults = {"unit": unit, "color": {"mode": "thresholds"},
                "thresholds": {"mode": "absolute", "steps": steps or [{"color": "text", "value": None}]}}
    if decimals is not None:
        defaults["decimals"] = decimals
    if line:
        # The line's scale: Grafana takes one min and max over every number of the query (tokens next to runs:
        # a flat line) unless fieldMinMax is on (StatPanel.tsx getValues, fieldOverrides.ts calculateRange).
        # min 0: the area starts at no runs. Neither changes the number or its colour (absolute thresholds).
        defaults["fieldMinMax"] = True
        defaults["min"] = 0
        # A cost keeps decimals 2 (cents; with none Grafana keeps about 3 digits: $45.67 shows $45.7). The price:
        # Grafana 13 rounds the line's min and max to them before uPlot (Sparkline getYRange, grafana#115030), so
        # when the largest bar of the range is under $0.005 both round to 0 and the line is flat (a limit in the
        # README and the guide). Grafana 12.3 does not round. No option gives the line other decimals than the number.
    p = {"id": id, "title": "", "type": "stat", "datasource": DS, "gridPos": {"x": x, "y": y, "w": w, "h": h},
         "description": desc, "targets": [target],
         "options": {"reduceOptions": {"values": False, "calcs": ["sum"] if line else ["lastNotNull"], "fields": f"/^{title}$/"},
                     "orientation": "auto", "textMode": "value_and_name", "colorMode": "value", "graphMode": "area" if line else "none",
                     "justifyMode": "auto", "wideLayout": False, "showPercentChange": False,
                     "text": {"titleSize": TITLE_SIZE, "valueSize": size}},
         "fieldConfig": {"defaults": defaults, "overrides": overrides}}
    if line:
        p["maxDataPoints"] = TILE_BARS
    if time_from:
        p["timeFrom"] = time_from
        p["hideTimeOverride"] = True
    return p


def timeseries(id, title, x, y, w, h, targets, desc, unit, legend_calcs=(), draw="line", stack=False, fill=10, interval=None,
               overrides=(), transformations=None, threshold=None, color=None, mn=0, span_nulls=False):
    # span_nulls: a rate or a percentile has no value in a bucket with no span; the line goes across such buckets.
    custom = {"drawStyle": draw, "lineWidth": 2 if draw == "line" else 1, "fillOpacity": fill, "spanNulls": span_nulls,
              "showPoints": "auto" if span_nulls else "never", "axisSoftMin": mn}
    if stack:
        custom["stacking"] = {"mode": "normal", "group": "A"}
    defaults = {"unit": unit, "custom": custom, "min": mn}
    if threshold is not None:
        # The alert line: a dashed line at the threshold of the alert rule (edit it to your rule's).
        defaults["thresholds"] = {"mode": "absolute", "steps": [{"color": "transparent", "value": None}, {"color": "red", "value": threshold}]}
        custom["thresholdsStyle"] = {"mode": "dashed"}
    if color:
        defaults["color"] = {"mode": "fixed", "fixedColor": color}
    p = {"id": id, "title": title, "type": "timeseries", "datasource": DS, "gridPos": {"x": x, "y": y, "w": w, "h": h},
         "description": desc, "targets": targets,
         "options": {"legend": {"showLegend": True, "displayMode": "list", "placement": "bottom", "calcs": list(legend_calcs)},
                     "tooltip": {"mode": "multi", "sort": "desc"}},
         "fieldConfig": {"defaults": defaults, "overrides": list(overrides)}}
    if interval:
        p["interval"] = interval
    if transformations:
        p["transformations"] = transformations
    return p


def table(id, title, x, y, w, h, target, desc, show, rename, overrides=(), sort_by=None):
    """A table of the columns `show` (display names, in this order), renamed by `rename`."""
    p = {"id": id, "title": title, "type": "table", "datasource": DS, "gridPos": {"x": x, "y": y, "w": w, "h": h},
         "description": desc, "targets": [target],
         "transformations": [{"id": "organize", "options": {
             "includeByName": {n: True for n in show}, "indexByName": {n: i for i, n in enumerate(show)}, "renameByName": rename}}],
         "options": {"showHeader": True, "cellHeight": "sm", "footer": {"show": False, "reducer": ["sum"], "countRows": False, "fields": ""}},
         "fieldConfig": {"defaults": {"custom": {"cellOptions": {"type": "auto"}, "inspect": False, "align": "auto", "minWidth": 50}},
                         "overrides": [by_name("Time", ("unit", "dateTimeAsLocalNoDateIfToday"), ("custom.width", 100)),
                                       by_name("Trace", ("custom.width", 130))] + list(overrides)}}
    if sort_by:
        p["options"]["sortBy"] = sort_by
    return p


# The run error rate per bar of POST /v1/traces/stats, and nothing else of the stats query.
ERROR_RATE_ONLY = [{"id": "filterFieldsByName", "options": {"include": {"pattern": "^(time|Time|Error rate per bar)$"}}}]


def error_rate(id, title, x, y, w, h, line, desc_extra=""):
    return timeseries(id, title, x, y, w, h, [q("A", queryType="stats", **RUN)],
                      f"Failed runs divided by runs, per bar (a run fails when one of its spans failed). The dashed line is an alert line at {int(line * 100)}%: "
                      "set it to the threshold of your alert rule (Edit, Thresholds). A bar with no run has no point." + desc_extra,
                      "percentunit", threshold=line, color="orange", transformations=ERROR_RATE_ONLY, span_nulls=True,
                      overrides=[by_name("Error rate per bar", ("displayName", f"error rate (dashed: alert line {int(line * 100)}%)"), ("decimals", 1))])


# ---------------------------------------------------------------------------------------------------- Overview (A)
def overview():
    S = q("A", queryType="stats", **RUN)
    runs_desc = "Runs (traces) that started in the time range, with the filters of the dashboard. The line: runs per bar."
    panels = [
        stat(1, "Runs", 0, 0, 4, TILE_H, S, "Traces", "sishort", runs_desc),
        stat(2, "Failed runs", 4, 0, 4, TILE_H, S, "Failed traces", "sishort", "Runs with a failed span. The line: failed runs per bar.",
             steps=[{"color": "text", "value": None}, {"color": "red", "value": 1}]),
        stat(3, "Error rate", 8, 0, 4, TILE_H, S, "Error rate", "percentunit", "Failed runs divided by runs. Orange from 1%, red from 5%.",
             steps=[{"color": "text", "value": None}, {"color": "orange", "value": 0.01}, {"color": "red", "value": 0.05}], decimals=1),
        stat(4, "p95 run time", 12, 0, 4, TILE_H, S, "Duration p95", "ms", "95% of the runs took this long or less (the end of the last span minus the start of the first)."),
        stat(5, "Tokens", 16, 0, 4, TILE_H, S, "Tokens", "sishort", "Input and output tokens of the runs. The line: tokens per bar."),
        stat(6, "Cost", 20, 0, 4, TILE_H, S, "Cost", "currencyUSD", "The cost of the runs. The line: cost per bar.", decimals=2),
        timeseries(7, "Cost by model", 0, TILE_H, 10, 9,
                   [q("A", queryType="metrics", metric="cost", kind="model_generation", splitBy="model", **SPAN)],
                   "The cost of the model calls (spans of the kind model_generation), one series per model, in buckets of at least 5 minutes. The legend gives the sum of the range.",
                   "currencyUSD", legend_calcs=["sum"], fill=25, interval="5m"),
        error_rate(8, "Error rate", 10, TILE_H, 7, 9, 0.05),
        timeseries(9, "p95 run time", 17, TILE_H, 7, 9,
                   [q("A", queryType="metrics", metric="duration", percentile=95, rootOnly=True, **ROOT),
                    q("B", queryType="metrics", metric="duration", percentile=50, rootOnly=True, **ROOT)],
                   "The 95th and the 50th percentile of the duration of the root spans (one per run), per bucket. The model filter does not apply: a root span has no model.",
                   "ms", color="purple", interval="5m", span_nulls=True,
                   overrides=[{"matcher": {"id": "byFrameRefID", "options": "A"}, "properties": [{"id": "displayName", "value": "p95"}]},
                              {"matcher": {"id": "byFrameRefID", "options": "B"}, "properties": [
                                  {"id": "displayName", "value": "p50"}, {"id": "color", "value": {"mode": "fixed", "fixedColor": "#b877d9"}}]}]),
        table(10, "Failed runs", 0, TILE_H + 9, 12, 8, q("A", queryType="traces", errorsOnly=True, limit=20, **RUN),
              "The newest runs with a failed span. Click a trace ID to open its waterfall.",
              ["Time", "Trace ID", "Name", "Service"], {"Trace ID": "Trace", "Name": "Agent"},
              overrides=[by_name("Agent", ("mappings", [AGENT]))]),
        table(11, "Slowest runs", 12, TILE_H + 9, 12, 8, q("A", queryType="traces", sort="slowest", limit=20, **RUN),
              "Runs above the p95 duration of the range, the slowest first. Click a trace ID to open its waterfall.",
              ["Time", "Trace ID", "Name", "Duration"], {"Trace ID": "Trace", "Name": "Agent"},
              overrides=[by_name("Agent", ("mappings", [AGENT])), by_name("Duration", ("custom.align", "right"))]),
    ]
    return dashboard("magpie-overview", "Magpie — Overview",
                     "Health of AI agent runs stored in Magpie: runs, failures, run time, tokens and cost, with the failed and the slowest runs.", panels)


# -------------------------------------------------------------------------------------------------------- Cost (B)
def cost():
    panels = [
        stat(1, "Spend in range", 0, 0, 6, 5, q("A", queryType="stats", **RUN), "Cost", "currencyUSD",
             "The cost of the runs that started in the time range. The line: cost per bar.", decimals=2, size=56),
        {**stat(2, "Unit cost, vs yesterday", 0, 5, 6, 4, q("A", queryType="stats", compareTo="1d", **RUN),
                "(Cost per trace|Cost per 1k tokens|Cost change)", "currencyUSD",
                "Cost per run (the average), cost per 1000 tokens (input and output), and the change of the cost against the same hours of the day before.",
                decimals=4),
         "title": "Unit cost, vs yesterday",  # a list of three numbers with their names, not a tile: it keeps its title
         "options": {"reduceOptions": {"values": False, "calcs": ["lastNotNull"], "fields": "/^(Cost per trace|Cost per 1k tokens|Cost change|Per run \\(avg\\)|Per 1k tokens|Same range yesterday)$/"},
                     "orientation": "horizontal", "textMode": "value_and_name", "colorMode": "value", "graphMode": "none",
                     "justifyMode": "auto", "wideLayout": True, "showPercentChange": False, "text": {"titleSize": 14, "valueSize": 14}},
         "fieldConfig": {"defaults": {"unit": "currencyUSD", "decimals": 4, "color": {"mode": "thresholds"},
                                      "thresholds": {"mode": "absolute", "steps": [{"color": "text", "value": None}]}},
                         "overrides": [by_name("Cost per trace", ("displayName", "Per run (avg)")),
                                       by_name("Cost per 1k tokens", ("displayName", "Per 1k tokens")),
                                       by_name("Cost change", ("displayName", "Same range yesterday"), ("unit", "percentunit"), ("decimals", 0),
                                               ("noValue", "no runs"),
                                               # No value takes the first threshold colour (green) unless a mapping
                                               # gives one: "no runs" is not a change, so it stays neutral.
                                               ("mappings", [{"type": "special", "options": {"match": "null+nan", "result": {"text": "no runs", "color": "text", "index": 0}}}]),
                                               ("thresholds", {"mode": "absolute", "steps": [{"color": "green", "value": None}, {"color": "orange", "value": 0}]}))]}},
        timeseries(3, "Cost per hour, by model", 6, 0, 18, 9,
                   [q("A", queryType="metrics", metric="cost", kind="model_generation", splitBy="model", **SPAN)],
                   "The cost of the model calls per hour (spans of the kind model_generation), one stacked bar per model.",
                   "currencyUSD", draw="bars", stack=True, fill=85, interval="1h"),
        table(4, "Cost by agent", 0, 9, 24, 7, q("A", queryType="stats", splitBy="name", splitLimit=10, **RUN),
              "Per agent (the name of the root span of a run): runs, the average cost of a run, tokens, cost, and its share of the cost of all runs. "
              "The 10 agents with the most runs.",
              ["Name", "Traces", "Cost per trace", "Input tokens", "Output tokens", "Cost", "Share of cost"],
              {"Name": "Agent", "Traces": "Runs", "Cost per trace": "Avg per run", "Input tokens": "Tokens in", "Output tokens": "Tokens out",
               "Share of cost": "Share of spend"},
              overrides=[by_name("Agent", ("mappings", [AGENT])),
                         by_name("Avg per run", ("decimals", 4)),
                         by_name("Tokens in", ("unit", "sishort")), by_name("Tokens out", ("unit", "sishort")),
                         by_name("Cost", ("decimals", 2)),
                         by_name("Share of spend", ("custom.cellOptions", {"type": "gauge", "mode": "basic", "valueDisplayMode": "text"}),
                                 ("min", 0), ("max", 1), ("decimals", 0), ("color", {"mode": "fixed", "fixedColor": "blue"}), ("custom.width", 420))]),
        table(5, "Most expensive runs", 0, 16, 14, 8, q("A", queryType="traces", sort="cost", limit=10, **RUN),
              "The runs of the range with the highest cost, the most expensive first. Click a trace ID to open its waterfall.",
              ["Time", "Trace ID", "Name", "Spans", "Cost"], {"Trace ID": "Trace", "Name": "Agent", "Spans": "Steps"},
              overrides=[by_name("Agent", ("mappings", [AGENT])), by_name("Cost", ("decimals", 4))]),
        timeseries(6, "Tokens per hour", 14, 16, 10, 8,
                   [q("A", queryType="metrics", metric="inputTokens", **SPAN), q("B", queryType="metrics", metric="outputTokens", **SPAN)],
                   "Input and output tokens per hour. The legend gives the sum of the range.", "sishort", legend_calcs=["sum"], interval="1h",
                   overrides=[{"matcher": {"id": "byFrameRefID", "options": "A"}, "properties": [{"id": "displayName", "value": "input"}]},
                              {"matcher": {"id": "byFrameRefID", "options": "B"}, "properties": [
                                  {"id": "displayName", "value": "output"}, {"id": "color", "value": {"mode": "fixed", "fixedColor": "yellow"}}]}]),
    ]
    return dashboard("magpie-cost", "Magpie — Cost",
                     "What AI agent runs stored in Magpie cost: spend, cost per hour by model, cost by agent, the most expensive runs, tokens.", panels)


# ----------------------------------------------------------------------------------------------------- On-call (C)
def oncall():
    S = q("A", queryType="stats", **RUN)
    panels = [
        stat(1, "Failed runs, last 15 min", 0, 0, 6, TILE_H, S, "Failed traces", "sishort",
             "Runs of the last 15 minutes with a failed span, and their line. Red from 1.", time_from="15m",
             steps=[{"color": "text", "value": None}, {"color": "red", "value": 1}]),
        stat(2, "Error rate, last 15 min", 6, 0, 6, TILE_H, S, "Error rate", "percentunit",
             "Failed runs divided by runs, in the last 15 minutes. Orange from 3% (the alert line), red from 10%. No line: a rate is not a sum of bars.",
             time_from="15m", decimals=1,
             steps=[{"color": "text", "value": None}, {"color": "orange", "value": 0.03}, {"color": "red", "value": 0.10}]),
        stat(3, "p95 run time", 12, 0, 6, TILE_H, S, "Duration p95", "ms", "95% of the runs of the time range took this long or less."),
        stat(4, "Runs per minute", 18, 0, 6, TILE_H, S, "Traces per minute", "short", "Runs of the time range divided by its minutes.", decimals=1),
        table(5, "Failed runs, newest first", 0, TILE_H, 24, 8, q("A", queryType="traces", errorsOnly=True, limit=20, **RUN),
              "The newest runs with a failed span: the agent, the step where the failure started (a failed span with no failed child) and its error. "
              "Open trace opens the waterfall.",
              ["Time", "Name", "Failed step", "Error", "Trace ID"], {"Name": "Agent", "Trace ID": "Trace"},
              overrides=[by_name("Agent", ("mappings", [AGENT]), ("custom.width", 160)),
                         by_name("Failed step", ("mappings", STEP_NAME), ("custom.width", 240)),
                         by_name("Error", ("custom.cellOptions", {"type": "color-text"}), ("color", {"mode": "fixed", "fixedColor": "red"})),
                         by_name("Trace", ("mappings", [OPEN_TRACE]), ("custom.align", "right"), ("custom.width", 140))]),
        error_rate(6, "Error rate, with the alert line", 0, TILE_H + 8, 9, 8, 0.03,
                   " The firing window of an alert shows when an alert rule is linked to this panel (Grafana draws its state changes)."),
        {"id": 7, "title": "Failures by step", "type": "bargauge", "datasource": DS, "gridPos": {"x": 9, "y": TILE_H + 8, "w": 7, "h": 8},
         "description": "Failed steps (spans with a parent) of the range by name, the most first. The model filter does not apply: a tool step has no model.",
         "targets": [q("A", queryType="metrics", metric="errors", splitBy="name", splitLimit=10, format="table", stepsOnly=True, errorsOnly=True, **STEP)],
         # Only the name and the count: with a second number ("Spans") Grafana adds the field name to each bar name.
         "transformations": [{"id": "filterFieldsByName", "options": {"include": {"names": ["name", "failed spans"]}}}],
         "options": {"reduceOptions": {"values": True, "calcs": [], "fields": "/^failed spans$/", "limit": 10},
                     "orientation": "horizontal", "displayMode": "basic", "valueMode": "text", "namePlacement": "left",
                     "showUnfilled": False, "sizing": "manual", "minVizHeight": 22, "maxVizHeight": 22, "minVizWidth": 8,
                     # 12 px: Grafana gives the name the width of the longest name at 12 px (bars of 22 px), so a larger
                     # name font cuts the long names.
                     "text": {"titleSize": 12, "valueSize": 14}},
         "fieldConfig": {"defaults": {"unit": "short", "min": 0, "decimals": 0, "color": {"mode": "fixed", "fixedColor": "red"},
                                      "thresholds": {"mode": "absolute", "steps": [{"color": "red", "value": None}]}},
                         "overrides": [by_name("name", ("mappings", STEP_NAME))]}},
        table(8, "Slowest steps (p95)", 16, TILE_H + 8, 8, 8,
              q("A", queryType="metrics", metric="duration", percentile=95, splitBy="name", splitLimit=10, format="table", stepsOnly=True, **STEP),
              "Steps (spans with a parent) by name, the slowest first: the number of calls and the 95th percentile of their duration. Orange from 10 s.",
              ["name", "Spans", "p95 duration"], {"name": "Step", "Spans": "Calls", "p95 duration": "p95"},
              overrides=[by_name("Step", ("mappings", STEP_NAME)), by_name("Calls", ("custom.width", 70), ("custom.align", "right")), by_name("p95", ("custom.width", 80), ("unit", "ms"), ("custom.cellOptions", {"type": "color-text"}), ("color", {"mode": "thresholds"}),
                                 ("thresholds", {"mode": "absolute", "steps": [{"color": "text", "value": None}, {"color": "orange", "value": 10000}]}))]),
    ]
    return dashboard("magpie-oncall", "Magpie — On-call",
                     "For the person on call: failures of the last 15 minutes, the failed runs with their failed step and error, error rate, the failing and the slowest steps.",
                     panels, refresh="30s")


def dashboard(uid, title, desc, panels, refresh=""):
    return {
        "__inputs": [], "__requires": [],
        "uid": uid,
        "title": title,
        "description": desc,
        "tags": ["magpie", "ai agents", "traces"],
        "editable": True,
        "graphTooltip": 1,
        "schemaVersion": 41,
        "version": 1,
        "time": {"from": "now-6h", "to": "now"},
        "timepicker": {},
        "timezone": "browser",
        "refresh": refresh,
        "links": [{"title": "Magpie", "type": "dashboards", "tags": ["magpie"], "asDropdown": True, "includeVars": True, "keepTime": True,
                   "icon": "external link", "targetBlank": False, "tooltip": "", "url": ""}],
        "annotations": {"list": [{"builtIn": 1, "datasource": {"type": "grafana", "uid": "-- Grafana --"}, "enable": True, "hide": True,
                                   "iconColor": "rgba(0, 211, 255, 1)", "name": "Annotations & Alerts", "type": "dashboard"}]},
        "templating": {"list": [
            # The data source of the provisioning example (uid magpie); with no such uid, Grafana takes the first Magpie one.
            {"name": "ds", "label": "Data source", "type": "datasource", "query": "magpiedb-magpie-datasource", "refresh": 1, "hide": 0,
             "current": {"selected": True, "text": "Magpie", "value": "magpie"}, "options": [], "regex": "", "includeAll": False, "multi": False},
            {"name": "service", "label": "Service", "type": "textbox", "query": "", "current": {"text": "", "value": ""}, "hide": 0,
             "description": "The service.name of the runs; empty for every service. Commas give a list. A text box: magpie-server cannot list services yet."},
            {"name": "model", "label": "Model", "type": "query", "datasource": DS, "query": {"refId": "model", "queryType": "values", "field": "model"},
             "definition": "values of model", "refresh": 2, "sort": 1, "multi": True, "includeAll": True, "allValue": "*",
             "current": {"text": ["All"], "value": ["$__all"]}, "options": [], "hide": 0, "regex": "",
             "description": "Runs that called this model. All keeps the spans with no model too (the custom all value * means any value)."},
            {"name": "environment", "label": "Environment", "type": "textbox", "query": "", "current": {"text": "", "value": ""}, "hide": 0,
             "description": "deployment.environment.name; empty for every environment. Commas give a list. A text box: magpie-server cannot list environments yet."},
            {"name": "search", "label": "Search", "type": "textbox", "query": "", "current": {"text": "", "value": ""}, "hide": 0,
             "description": "Words in prompts: runs with a span whose input or output has every word (on step and model panels: the span itself)."},
        ]},
        "panels": panels,
    }


paths = []
for name, d in [("magpie-overview.json", overview()), ("magpie-cost.json", cost()), ("magpie-oncall.json", oncall())]:
    paths.append(os.path.join(OUT, name))
    with open(paths[-1], "w") as f:
        json.dump(d, f, indent=2, ensure_ascii=False)
        f.write("\n")
    print(name, "panels", len(d["panels"]))
# The format of the repo (npm run lint checks it with prettier): the plugin folder has the prettier of package.json.
subprocess.run(["npx", "prettier", "--log-level", "warn", "--write", *paths], cwd=os.path.dirname(os.path.dirname(OUT)), check=True)
