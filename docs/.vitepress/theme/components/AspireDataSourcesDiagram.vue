<template>
  <figure class="inn-diagram">
    <svg
      viewBox="0 0 860 310"
      role="img"
      aria-labelledby="aspire-diagram-title aspire-diagram-desc"
      xmlns="http://www.w3.org/2000/svg"
    >
      <title id="aspire-diagram-title">Aspire backend data sources</title>
      <desc id="aspire-diagram-desc">
        innovate-aspire reads AppHosts, resources, console logs, integrations, and doctor checks
        from the Aspire CLI; structured logs and distributed trace spans from the running AppHost
        dashboard HTTPS API; and metric instruments and time-series points from the dashboard's
        read-only SQLite WAL database.
      </desc>
      <defs>
        <marker id="asp-arrow" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="6.5" markerHeight="6.5" orient="auto">
          <path d="M 0 1.5 L 9 5 L 0 8.5 z" fill="var(--vp-c-text-2)" />
        </marker>
      </defs>

      <!-- Left: innovate-aspire -->
      <rect x="20" y="96" width="186" height="118" rx="8" fill="var(--inn-surface-0)" stroke="var(--inn-aspire)" stroke-width="1.7" />
      <text x="36" y="124" font-family="var(--vp-font-family-mono)" font-size="13.5" font-weight="700" fill="var(--vp-c-text-1)">innovate-aspire</text>
      <text x="36" y="146" font-size="11.5" fill="var(--vp-c-text-2)">One Session per</text>
      <text x="36" y="164" font-size="11.5" fill="var(--vp-c-text-2)">selected AppHost.</text>
      <text x="36" y="188" font-size="11.5" fill="var(--vp-c-text-2)">Aborts all tasks on</text>
      <text x="36" y="204" font-size="11.5" fill="var(--vp-c-text-2)">switch or restart.</text>

      <!-- Right source 1: Aspire CLI -->
      <rect x="278" y="18" width="268" height="82" rx="8" fill="var(--inn-surface-0)" stroke="var(--inn-border)" stroke-width="1.4" />
      <text x="294" y="42" font-size="12.5" font-weight="600" fill="var(--vp-c-text-1)">1. Aspire CLI + dotnet</text>
      <text x="294" y="61" font-family="var(--vp-font-family-mono)" font-size="10.8" fill="var(--vp-c-text-2)">ps, describe, logs, start/stop</text>
      <text x="294" y="78" font-family="var(--vp-font-family-mono)" font-size="10.8" fill="var(--vp-c-text-2)">resource, doctor, new, add, export</text>

      <!-- Right source 2: Dashboard API -->
      <rect x="278" y="114" width="268" height="82" rx="8" fill="var(--inn-surface-0)" stroke="var(--inn-border)" stroke-width="1.4" />
      <text x="294" y="138" font-size="12.5" font-weight="600" fill="var(--vp-c-text-1)">2. Dashboard HTTPS API</text>
      <text x="294" y="157" font-family="var(--vp-font-family-mono)" font-size="10.8" fill="var(--vp-c-text-2)">/api/telemetry/logs?follow=true</text>
      <text x="294" y="174" font-family="var(--vp-font-family-mono)" font-size="10.8" fill="var(--vp-c-text-2)">/api/telemetry/spans?follow=true</text>

      <!-- Right source 3: SQLite WAL -->
      <rect x="278" y="210" width="268" height="82" rx="8" fill="var(--inn-surface-0)" stroke="var(--inn-border)" stroke-width="1.4" />
      <text x="294" y="234" font-size="12.5" font-weight="600" fill="var(--vp-c-text-1)">3. SQLite WAL database</text>
      <text x="294" y="253" font-family="var(--vp-font-family-mono)" font-size="10.8" fill="var(--vp-c-text-2)">~/.aspire/dashboard/runs/&lt;id&gt;/</text>
      <text x="294" y="270" font-size="11" fill="var(--vp-c-text-2)">Read-only poll (1s) for metrics</text>

      <!-- Far right: What each feeds -->
      <rect x="598" y="18" width="242" height="82" rx="8" fill="var(--inn-surface-1)" stroke="var(--inn-border-weak)" stroke-width="1.2" />
      <text x="614" y="42" font-size="12" font-weight="600" fill="var(--vp-c-text-1)">Feeds</text>
      <text x="614" y="61" font-size="11.5" fill="var(--vp-c-text-2)">AppHosts, Resources, Console,</text>
      <text x="614" y="79" font-size="11.5" fill="var(--vp-c-text-2)">Settings checks, dashboard key</text>

      <rect x="598" y="114" width="242" height="82" rx="8" fill="var(--inn-surface-1)" stroke="var(--inn-border-weak)" stroke-width="1.2" />
      <text x="614" y="42" opacity="0">.</text>
      <text x="614" y="138" font-size="12" font-weight="600" fill="var(--vp-c-text-1)">Feeds</text>
      <text x="614" y="157" font-size="11.5" fill="var(--vp-c-text-2)">Structured logs &amp; Traces</text>
      <text x="614" y="175" font-size="11.5" fill="var(--vp-c-text-2)">Authenticated with x-api-key</text>

      <rect x="598" y="210" width="242" height="82" rx="8" fill="var(--inn-surface-1)" stroke="var(--inn-border-weak)" stroke-width="1.2" />
      <text x="614" y="234" font-size="12" font-weight="600" fill="var(--vp-c-text-1)">Feeds</text>
      <text x="614" y="253" font-size="11.5" fill="var(--vp-c-text-2)">Metrics instruments &amp; points</text>
      <text x="614" y="271" font-size="11.5" fill="var(--vp-c-text-2)">Only queries watched instrument</text>

      <!-- Connectors -->
      <path d="M 206 130 L 242 130 L 242 59 L 276 59" fill="none" stroke="var(--vp-c-text-2)" stroke-width="1.5" marker-end="url(#asp-arrow)" />
      <line x1="206" y1="155" x2="276" y2="155" stroke="var(--vp-c-text-2)" stroke-width="1.5" marker-end="url(#asp-arrow)" />
      <path d="M 206 180 L 242 180 L 242 251 L 276 251" fill="none" stroke="var(--vp-c-text-2)" stroke-width="1.5" marker-end="url(#asp-arrow)" />

      <line x1="546" y1="59" x2="596" y2="59" stroke="var(--vp-c-text-2)" stroke-width="1.5" marker-end="url(#asp-arrow)" />
      <line x1="546" y1="155" x2="596" y2="155" stroke="var(--vp-c-text-2)" stroke-width="1.5" marker-end="url(#asp-arrow)" />
      <line x1="546" y1="251" x2="596" y2="251" stroke="var(--vp-c-text-2)" stroke-width="1.5" marker-end="url(#asp-arrow)" />
    </svg>
    <figcaption class="inn-diagram-caption">
      The hidden <code>aspire-dashboard</code> resource discovered via <code>aspire describe</code> provides the base URL, API key, and start time that unlock both the HTTPS streams and the SQLite metrics database.
    </figcaption>
  </figure>
</template>
