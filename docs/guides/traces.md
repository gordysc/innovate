# Traces

The Traces page collects distributed OpenTelemetry spans from the selected AppHost's dashboard API, assembles them into traces (keeping up to 10,000 newest traces), and lets you drill into a nested span waterfall.

## Traces list

The default view lists traces newest first with four columns: **Time**, **Name** (highlighting error traces with an alert icon and error count pill), **Spans** (color-coded chips showing each service and span count), and **Duration** (a relative bar scaled to the slowest visible trace plus formatted duration).

Filter the list using:

- **Search**: matches trace title, trace ID, root resource, service names, span names, status messages, and span attributes. Press <kbd>Esc</kbd> to clear.
- **Resource**: show only traces that touch a specific service.
- **Minimum duration**: **Any duration**, `≥ 10 ms`, `≥ 50 ms`, `≥ 100 ms`, `≥ 500 ms`, or `≥ 1 s`.
- **Errors only**: toggle (labeled **Errors (N)** when error traces exist) to show only traces containing at least one error span.
- **Pause / Resume**: freezes the list to the set of trace IDs visible when paused so new requests do not shift rows while you investigate.

## Trace waterfall and span inspector

Click or open any trace row to switch into the waterfall view.

<AppScreenshot
  name="trace-waterfall"
  alt="Trace waterfall for POST /checkout showing five nested spans across webfrontend and basket-api with a 627 ms error span, and the right-side span inspector showing status, timing, attributes, links, and correlated logs"
  caption="Each service keeps a consistent color across the waterfall, and selecting any span opens its timing, attributes, events, links, and correlated logs."
/>

- **Timeline and nesting**: spans nest by parent-child relationship. Use the disclosure arrows on individual spans, or **Collapse all** / **Expand all** in the toolbar, to manage deep trees. Each bar shows its offset and duration relative to the full trace ruler.
- **Correlated logs**: click **Logs** in the toolbar to open [Structured logs](/guides/logs#structured-logs) pre-filtered to this trace ID.
- **Copy trace ID**: click the copy icon in the toolbar to copy the full trace ID.
- **Span inspector**: clicking a span shows:
  - **Status**: error callout when the span failed.
  - **Timing**: duration, percentage of total trace time, start offset, start time, and end time.
  - **Span metadata**: service, instance, kind (`Server`, `Client`, `Internal`, `Producer`, `Consumer`), instrumentation scope, span ID, and parent ID.
  - **Attributes and events**: all span attributes and timestamped span events.
  - **Links**: clickable links to related traces or spans.
  - **Correlated logs**: log entries belonging to this span (click a log to open it in [Structured logs](/guides/logs#structured-logs), or click **View all N trace logs** when the trace has more).

Click **Traces** (or the back arrow in narrow windows) to return to the traces list. Pressing <kbd>Esc</kbd> closes the span inspector first, and pressing <kbd>Esc</kbd> again returns to the traces list.
