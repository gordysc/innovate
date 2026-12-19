<template>
  <figure class="inn-diagram">
    <svg
      viewBox="0 0 860 390"
      role="img"
      aria-labelledby="crate-diagram-title crate-diagram-desc"
      xmlns="http://www.w3.org/2000/svg"
    >
      <title id="crate-diagram-title">Innovate workspace crates and IO boundary</title>
      <desc id="crate-diagram-desc">
        The innovate UI crate depends on innovate-core, innovate-docker, and innovate-aspire. The UI
        sends Commands and receives Events. Only innovate-docker and innovate-aspire perform IO,
        talking to the Docker Engine, Docker CLI, Aspire CLI, AppHost dashboard HTTPS API, and
        SQLite metrics database.
      </desc>
      <defs>
        <marker id="arrow-brand" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="6.5" markerHeight="6.5" orient="auto-start-reverse">
          <path d="M 0 1.5 L 9 5 L 0 8.5 z" fill="var(--vp-c-brand-1)" />
        </marker>
        <marker id="arrow-muted" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="6.5" markerHeight="6.5" orient="auto-start-reverse">
          <path d="M 0 1.5 L 9 5 L 0 8.5 z" fill="var(--vp-c-text-2)" />
        </marker>
      </defs>

      <!-- Zone backgrounds -->
      <rect x="14" y="16" width="248" height="354" rx="10" fill="var(--inn-surface-0)" stroke="var(--inn-border-weak)" stroke-width="1.2" />
      <text x="30" y="40" font-size="11" font-weight="600" fill="var(--vp-c-text-2)" letter-spacing="0.06em">NO IO · GPU WINDOW</text>

      <rect x="292" y="16" width="276" height="354" rx="10" fill="var(--inn-surface-0)" stroke="var(--inn-border-weak)" stroke-width="1.2" />
      <text x="308" y="40" font-size="11" font-weight="600" fill="var(--vp-c-text-2)" letter-spacing="0.06em">ASYNC IO · TOKIO RUNTIME</text>

      <rect x="598" y="16" width="248" height="354" rx="10" fill="var(--inn-surface-0)" stroke="var(--inn-border-weak)" stroke-width="1.2" stroke-dasharray="4 4" />
      <text x="614" y="40" font-size="11" font-weight="600" fill="var(--vp-c-text-2)" letter-spacing="0.06em">LOCAL TOOLS &amp; SERVICES</text>

      <!-- innovate crate -->
      <rect x="30" y="60" width="216" height="148" rx="8" fill="var(--inn-surface-1)" stroke="var(--vp-c-brand-1)" stroke-width="1.6" />
      <text x="46" y="86" font-family="var(--vp-font-family-mono)" font-size="13.5" font-weight="700" fill="var(--vp-c-text-1)">innovate</text>
      <text x="46" y="106" font-size="12" fill="var(--vp-c-text-2)">App state, 13 pages, Rune UI</text>
      <text x="46" y="126" font-size="11.5" fill="var(--vp-c-text-2)">• App::apply &amp; App::changed()</text>
      <text x="46" y="145" font-size="11.5" fill="var(--vp-c-text-2)">• Command palette &amp; Confirm</text>
      <text x="46" y="164" font-size="11.5" fill="var(--vp-c-text-2)">• Demo data &amp; snapshot scenes</text>
      <text x="46" y="183" font-size="11.5" fill="var(--vp-c-text-2)">• settings.json persistence</text>

      <!-- innovate-core crate -->
      <rect x="30" y="242" width="216" height="110" rx="8" fill="var(--inn-surface-1)" stroke="var(--inn-border)" stroke-width="1.4" />
      <text x="46" y="268" font-family="var(--vp-font-family-mono)" font-size="13.5" font-weight="700" fill="var(--vp-c-text-1)">innovate-core</text>
      <text x="46" y="288" font-size="12" fill="var(--vp-c-text-2)">Shared types &amp; contract (no IO)</text>
      <text x="46" y="308" font-size="11.5" fill="var(--vp-c-text-2)">• Command, Event, EventSink, Op</text>
      <text x="46" y="327" font-size="11.5" fill="var(--vp-c-text-2)">• Docker, Aspire &amp; OTLP models</text>

      <!-- innovate-docker crate -->
      <rect x="308" y="60" width="244" height="132" rx="8" fill="var(--inn-surface-1)" stroke="var(--inn-docker)" stroke-width="1.6" />
      <text x="324" y="86" font-family="var(--vp-font-family-mono)" font-size="13.5" font-weight="700" fill="var(--vp-c-text-1)">innovate-docker</text>
      <text x="324" y="106" font-size="12" fill="var(--vp-c-text-2)">Docker Engine backend (bollard)</text>
      <text x="324" y="126" font-size="11.5" fill="var(--vp-c-text-2)">• Endpoint discovery &amp; backoff</text>
      <text x="324" y="145" font-size="11.5" fill="var(--vp-c-text-2)">• Event stream &amp; coalesced lists</text>
      <text x="324" y="164" font-size="11.5" fill="var(--vp-c-text-2)">• Stats, logs, exec &amp; Compose CLI</text>

      <!-- innovate-aspire crate -->
      <rect x="308" y="216" width="244" height="136" rx="8" fill="var(--inn-surface-1)" stroke="var(--inn-aspire)" stroke-width="1.6" />
      <text x="324" y="242" font-family="var(--vp-font-family-mono)" font-size="13.5" font-weight="700" fill="var(--vp-c-text-1)">innovate-aspire</text>
      <text x="324" y="262" font-size="12" fill="var(--vp-c-text-2)">Aspire CLI &amp; telemetry backend</text>
      <text x="324" y="282" font-size="11.5" fill="var(--vp-c-text-2)">• .NET 11 SDK &amp; CLI detection</text>
      <text x="324" y="301" font-size="11.5" fill="var(--vp-c-text-2)">• ps, describe, logs, new, add</text>
      <text x="324" y="320" font-size="11.5" fill="var(--vp-c-text-2)">• OTLP logs/spans &amp; SQLite metrics</text>

      <!-- External tools -->
      <rect x="614" y="60" width="216" height="58" rx="8" fill="var(--inn-surface-1)" stroke="var(--inn-border)" stroke-width="1.2" />
      <text x="630" y="85" font-size="12.5" font-weight="600" fill="var(--vp-c-text-1)">Docker Engine API</text>
      <text x="630" y="103" font-size="11" fill="var(--vp-c-text-2)">Socket, named pipe, or DOCKER_HOST</text>

      <rect x="614" y="130" width="216" height="58" rx="8" fill="var(--inn-surface-1)" stroke="var(--inn-border)" stroke-width="1.2" />
      <text x="630" y="155" font-size="12.5" font-weight="600" fill="var(--vp-c-text-1)">docker compose CLI</text>
      <text x="630" y="173" font-size="11" fill="var(--vp-c-text-2)">Project up, stop, restart, down</text>

      <rect x="614" y="216" width="216" height="44" rx="8" fill="var(--inn-surface-1)" stroke="var(--inn-border)" stroke-width="1.2" />
      <text x="630" y="242" font-size="12.5" font-weight="600" fill="var(--vp-c-text-1)">Aspire CLI &amp; dotnet</text>

      <rect x="614" y="268" width="216" height="40" rx="8" fill="var(--inn-surface-1)" stroke="var(--inn-border)" stroke-width="1.2" />
      <text x="630" y="292" font-size="12.5" font-weight="600" fill="var(--vp-c-text-1)">Dashboard HTTPS API</text>

      <rect x="614" y="316" width="216" height="40" rx="8" fill="var(--inn-surface-1)" stroke="var(--inn-border)" stroke-width="1.2" />
      <text x="630" y="340" font-size="12.5" font-weight="600" fill="var(--vp-c-text-1)">dashboard.db (SQLite)</text>

      <!-- Arrows: UI <-> Backends -->
      <line x1="246" y1="108" x2="306" y2="108" stroke="var(--vp-c-brand-1)" stroke-width="1.7" marker-end="url(#arrow-brand)" />
      <line x1="308" y1="138" x2="248" y2="138" stroke="var(--vp-c-text-2)" stroke-width="1.5" marker-end="url(#arrow-muted)" />
      <text x="277" y="101" text-anchor="middle" font-size="10" font-weight="600" fill="var(--vp-c-brand-1)">Cmd</text>
      <text x="277" y="153" text-anchor="middle" font-size="10" fill="var(--vp-c-text-2)">Event</text>

      <path d="M 246 168 L 272 168 L 272 258 L 306 258" fill="none" stroke="var(--vp-c-brand-1)" stroke-width="1.7" marker-end="url(#arrow-brand)" />
      <path d="M 308 282 L 262 282 L 262 184 L 248 184" fill="none" stroke="var(--vp-c-text-2)" stroke-width="1.5" marker-end="url(#arrow-muted)" />

      <!-- Dependency line: innovate -> innovate-core -->
      <line x1="138" y1="208" x2="138" y2="240" stroke="var(--vp-c-text-2)" stroke-width="1.3" stroke-dasharray="3 3" marker-end="url(#arrow-muted)" />

      <!-- Arrows: Backends <-> External -->
      <line x1="552" y1="90" x2="612" y2="90" stroke="var(--vp-c-text-2)" stroke-width="1.5" marker-start="url(#arrow-muted)" marker-end="url(#arrow-muted)" />
      <line x1="552" y1="158" x2="612" y2="158" stroke="var(--vp-c-text-2)" stroke-width="1.5" marker-start="url(#arrow-muted)" marker-end="url(#arrow-muted)" />
      <line x1="552" y1="238" x2="612" y2="238" stroke="var(--vp-c-text-2)" stroke-width="1.5" marker-start="url(#arrow-muted)" marker-end="url(#arrow-muted)" />
      <line x1="552" y1="288" x2="612" y2="288" stroke="var(--vp-c-text-2)" stroke-width="1.5" marker-start="url(#arrow-muted)" marker-end="url(#arrow-muted)" />
      <line x1="552" y1="336" x2="612" y2="336" stroke="var(--vp-c-text-2)" stroke-width="1.5" marker-end="url(#arrow-muted)" />
    </svg>
    <figcaption class="inn-diagram-caption">
      All three crates share types from <code>innovate-core</code>. Only the two backend crates touch sockets, child processes, HTTP, or SQLite.
    </figcaption>
  </figure>
</template>
