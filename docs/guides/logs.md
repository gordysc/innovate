# Console and structured logs

Innovate separates raw process output from OpenTelemetry structured log records into two dedicated pages: **Console** and **Structured logs**.

## Console output

The **Console** page streams live stdout and stderr from every resource in the selected AppHost (powered by `aspire logs --format Json --follow -t`). Each source keeps up to 20,000 recent lines in memory.

<AppScreenshot
  name="console"
  alt="Console page displaying color-coded stdout and stderr lines interleaved across Shop resources, with resource picker, search box, and toolbar controls"
  caption="Console preserves ANSI colors and prefixes each line with a steady color per resource when showing all resources."
/>

### Reading and searching console lines

- **Resource filter**: view **All resources** interleaved (each line prefixed with its resource name) or narrow to a single resource.
- **In-place search**: type in **Search console…** to highlight matches without hiding surrounding context. Press <kbd>Enter</kbd> and <kbd>Shift</kbd>+<kbd>Enter</kbd> (or use the up/down chevrons) to step through matches. Press <kbd>Esc</kbd> to clear.
- **Timestamps** (clock icon): toggles local timestamps (`HH:MM:SS.mmm`) in front of each line.
- **Wrap lines** (wrap icon): toggles line wrapping and saves the preference to [Settings](/guides/settings).
- **Pause and follow**: scrolling up or stepping to a search match pauses auto-scroll and shows a **Paused** pill and a **Jump to end** button.
- **Clear console** (broom icon): clears the in-memory console buffer for the current AppHost. This affects only what is displayed in Innovate; it does not modify any log files on disk.
- **Save to file** (download icon): writes the currently displayed plain-text lines to a `.log` or `.txt` file using your native save dialog.

## Structured logs

The **Structured logs** page streams OpenTelemetry log records from the running AppHost's dashboard API and keeps up to 10,000 records in memory (matching Aspire's own dashboard).

<AppScreenshot
  name="logs-inspector"
  alt="Structured logs page filtered by attribute BasketId = 8812 showing four basket-api errors and the inspector displaying the message, exception stack trace, Trace ID link, details, and attributes"
  caption="Structured logs support severity, resource, text, trace, and attribute filters, with direct links into Traces."
/>

### Filtering structured logs

- **Text search**: matches against message text, category/source, resource name, and attribute keys or values. Press <kbd>Esc</kbd> to clear.
- **Resource**: filter to a single service.
- **Minimum level**: filter by **All levels**, **Debug+**, **Info+**, **Warning+**, **Error+**, or **Critical**.
- **Attribute filter**: click **Attribute** to add structured filters using `=`, `!=`, or `contains` against any attribute key (or built-in fields such as `category`, `resource`, `instance`, `event_name`, `trace_id`, or `span_id`). Common keys from the current logs appear as quick-fill chips. Active attribute and trace filters show as removable chips below the filter bar.
- **Pause and Resume**: click **Pause** to freeze the table while incoming records keep buffering in the background. The **Resume** button shows how many new entries arrived while paused (for example, `Resume (+12)`).

### Inspecting a log record

Click any row to open the inspector pane:

- **Message and exception**: full formatted message, exception type banner, and selectable stack trace.
- **Trace correlation**: when a log record carries a `Trace ID` and `Span ID`, click **View trace** or **Open trace at this span** to jump straight to that span in the [Traces](/guides/traces) waterfall.
- **Details and attributes**: timestamp, resource, instance, category, event name, a **Copy message** button in the header, selectable text throughout, and every OpenTelemetry attribute with `=` and `!=` buttons to add an attribute filter directly from a row.
