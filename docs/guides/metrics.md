# Metrics

The Metrics page browses OpenTelemetry instruments reported by the selected AppHost, plots kind-aware time-series charts, and lists timestamped values. Metrics are read directly from the dashboard's SQLite database; see [The Aspire backend](/architecture/aspire-backend#what-comes-from-the-sqlite-metrics-database) for how this works.

<AppScreenshot
  name="metrics-counter"
  alt="Metrics page showing the grouped instrument browser on the left and the dotnet.gc.collections counter chart on the right with a 15 min window, Rate/Total toggle, summary statistics, and values table"
  caption="Instruments are grouped by resource and meter on the left; selecting one streams only that instrument's points."
/>

## Browsing instruments

The left pane groups instruments by **Resource** (with each service's color swatch) and **Meter** (instrumentation scope), showing each instrument's name and kind (`Counter`, `Up/Down`, `Gauge`, or `Hist`).

- Use **Search instruments…** (press <kbd>Esc</kbd> to clear) or the **Resource** picker to filter the browser.
- Only the selected instrument is queried on each poll; switching instruments clears stale attribute filters and requests points for the newly selected instrument.
- Click **Pause** in the toolbar to stop polling updates while you inspect a chart or table. Changing the time window or selecting another instrument resumes polling automatically.

## Charts, modes, and dimensions

Above the chart, Innovate displays the instrument's name, kind badge, human-readable unit (translated from UCUM units such as `By`, `s`, `ms`, `%`, or `{request}`), description, resource, and meter.

Use the controls strip to shape the chart:

- **Time window**: `1 min`, `5 min`, `15 min` (default), `30 min`, `1 hour`, `3 hours`, `6 hours`, or `12 hours`.
- **Counter mode** (for monotonic counters): switch between **Rate** (per second) and **Total**.
- **Histogram mode** (for histograms): switch between **Percentiles** (`P50`, `P90`, `P99`) and **Count**.
- **Split series** (when dimensions exist): view **Combined** (default), **All attributes**, or **Split by `<attribute>`** to plot one line per dimension value.
- **Attribute filters**: filter to a specific value for any dimension that has multiple values.

Summary tiles above the chart show **Latest**, **Min**, **Average**, and **Max** for a single series, or the latest value per series when plotting multiple lines. Hover across the line chart to inspect individual time buckets.

## Values table

Below the chart, the **Values** table lists recent buckets with their formatted timestamps and values (showing up to 40 rows by default, with an option to expand all rows).
