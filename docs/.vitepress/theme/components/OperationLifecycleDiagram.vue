<template>
  <figure class="inn-diagram">
    <svg
      viewBox="0 0 860 320"
      role="img"
      aria-labelledby="op-diagram-title op-diagram-desc"
      xmlns="http://www.w3.org/2000/svg"
    >
      <title id="op-diagram-title">Life of a user operation in Innovate</title>
      <desc id="op-diagram-desc">
        A button click optionally passes through App::ask for confirmation, calls App::start to
        record an Op and mark the row busy, sends a Command over an unbounded channel to a backend
        task, emits zero or more Event::OpProgress updates, and ends in exactly one
        Event::OpFinished that clears the busy state and shows a toast if needed.
      </desc>
      <defs>
        <marker id="op-arrow-brand" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="6.5" markerHeight="6.5" orient="auto">
          <path d="M 0 1.5 L 9 5 L 0 8.5 z" fill="var(--vp-c-brand-1)" />
        </marker>
        <marker id="op-arrow-muted" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="6.5" markerHeight="6.5" orient="auto">
          <path d="M 0 1.5 L 9 5 L 0 8.5 z" fill="var(--vp-c-text-2)" />
        </marker>
      </defs>

      <!-- Top row: UI thread -->
      <text x="20" y="24" font-size="11" font-weight="600" fill="var(--vp-c-text-2)" letter-spacing="0.06em">UI THREAD (SYNCHRONOUS)</text>

      <!-- Step 1 -->
      <rect x="20" y="38" width="150" height="76" rx="8" fill="var(--inn-surface-0)" stroke="var(--inn-border)" stroke-width="1.4" />
      <text x="34" y="64" font-size="12.5" font-weight="600" fill="var(--vp-c-text-1)">1. Click action</text>
      <text x="34" y="83" font-size="11" fill="var(--vp-c-text-2)">Destructive actions</text>
      <text x="34" y="99" font-size="11" fill="var(--vp-c-text-2)">go via App::ask</text>

      <!-- Step 2 -->
      <rect x="206" y="38" width="194" height="76" rx="8" fill="var(--inn-surface-0)" stroke="var(--vp-c-brand-1)" stroke-width="1.6" />
      <text x="220" y="64" font-family="var(--vp-font-family-mono)" font-size="12" font-weight="700" fill="var(--vp-c-text-1)">2. App::start()</text>
      <text x="220" y="83" font-size="11" fill="var(--vp-c-text-2)">Creates Op(id, key, title)</text>
      <text x="220" y="99" font-size="11" fill="var(--vp-c-text-2)">Row busy + sidebar card</text>

      <!-- Step 5 -->
      <rect x="444" y="38" width="190" height="76" rx="8" fill="var(--inn-surface-0)" stroke="var(--inn-border)" stroke-width="1.4" />
      <text x="458" y="64" font-family="var(--vp-font-family-mono)" font-size="12" font-weight="700" fill="var(--vp-c-text-1)">5. App::apply()</text>
      <text x="458" y="83" font-size="11" fill="var(--vp-c-text-2)">Batches events per frame</text>
      <text x="458" y="99" font-size="11" fill="var(--vp-c-text-2)">Updates ops &amp; calls changed()</text>

      <!-- Step 6 -->
      <rect x="670" y="38" width="170" height="76" rx="8" fill="var(--inn-surface-0)" stroke="var(--inn-good)" stroke-width="1.5" />
      <text x="684" y="64" font-size="12.5" font-weight="600" fill="var(--vp-c-text-1)">6. Settled UI</text>
      <text x="684" y="83" font-size="11" fill="var(--vp-c-text-2)">Row clears; toast on err,</text>
      <text x="684" y="99" font-size="11" fill="var(--vp-c-text-2)">detail, or duration &gt; 3s</text>

      <!-- Divider -->
      <line x1="20" y1="158" x2="840" y2="158" stroke="var(--inn-border)" stroke-width="1.2" stroke-dasharray="5 5" />
      <text x="20" y="182" font-size="11" font-weight="600" fill="var(--vp-c-text-2)" letter-spacing="0.06em">BACKEND TASK (TOKIO RUNTIME)</text>

      <!-- Step 3 -->
      <rect x="180" y="198" width="236" height="94" rx="8" fill="var(--inn-surface-0)" stroke="var(--inn-docker)" stroke-width="1.5" />
      <text x="194" y="224" font-size="12.5" font-weight="600" fill="var(--vp-c-text-1)">3. Run async work</text>
      <text x="194" y="244" font-size="11" fill="var(--vp-c-text-2)">Engine API, CLI process, or stream</text>
      <text x="194" y="262" font-size="11" fill="var(--vp-c-text-2)">Emits optional Event::OpProgress</text>
      <text x="194" y="279" font-size="11" fill="var(--vp-c-text-2)">(fraction + status message)</text>

      <!-- Step 4 -->
      <rect x="466" y="198" width="244" height="94" rx="8" fill="var(--inn-surface-0)" stroke="var(--inn-aspire)" stroke-width="1.5" />
      <text x="480" y="224" font-family="var(--vp-font-family-mono)" font-size="12" font-weight="700" fill="var(--vp-c-text-1)">4. Event::OpFinished</text>
      <text x="480" y="244" font-size="11" fill="var(--vp-c-text-2)">Guaranteed exactly once per OpId</text>
      <text x="480" y="262" font-size="11" fill="var(--vp-c-text-2)">Ok(Option&lt;detail&gt;) or Err(sentence)</text>
      <text x="480" y="279" font-size="11" fill="var(--vp-c-text-2)">OpGuard finishes even if dropped</text>

      <!-- Connecting arrows -->
      <line x1="170" y1="76" x2="204" y2="76" stroke="var(--vp-c-brand-1)" stroke-width="1.6" marker-end="url(#op-arrow-brand)" />
      <line x1="298" y1="114" x2="298" y2="196" stroke="var(--vp-c-brand-1)" stroke-width="1.6" marker-end="url(#op-arrow-brand)" />
      <text x="308" y="148" font-family="var(--vp-font-family-mono)" font-size="10.5" fill="var(--vp-c-brand-1)">Command</text>

      <line x1="416" y1="245" x2="464" y2="245" stroke="var(--vp-c-text-2)" stroke-width="1.6" marker-end="url(#op-arrow-muted)" />

      <!-- Progress loop back to App::apply -->
      <path d="M 380 198 L 380 142 L 500 142 L 500 116" fill="none" stroke="var(--vp-c-text-2)" stroke-width="1.3" stroke-dasharray="3 3" marker-end="url(#op-arrow-muted)" />
      <text x="440" y="136" text-anchor="middle" font-family="var(--vp-font-family-mono)" font-size="10" fill="var(--vp-c-text-2)">OpProgress</text>

      <!-- Finished arrow up to App::apply -->
      <line x1="572" y1="198" x2="572" y2="116" stroke="var(--vp-c-text-2)" stroke-width="1.6" marker-end="url(#op-arrow-muted)" />
      <text x="582" y="148" font-family="var(--vp-font-family-mono)" font-size="10.5" fill="var(--vp-c-text-2)">EventSink</text>

      <line x1="634" y1="76" x2="668" y2="76" stroke="var(--vp-c-brand-1)" stroke-width="1.6" marker-end="url(#op-arrow-brand)" />
    </svg>
    <figcaption class="inn-diagram-caption">
      Every user-started operation carries a unique <code>OpId</code> and ends in one <code>Event::OpFinished</code>, so rows never stay stuck in a busy state.
    </figcaption>
  </figure>
</template>
