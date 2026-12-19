<script setup lang="ts">
import { withBase } from 'vitepress'
import AppScreenshot from './AppScreenshot.vue'

interface Feature {
  title: string
  description: string
  link: string
  cta: string
  icon: 'overview' | 'resources' | 'traces' | 'containers' | 'images' | 'architecture'
}

const features: Feature[] = [
  {
    title: 'Problems first, then everything else',
    description:
      'Overview puts failed AppHosts, unhealthy containers, and recent error logs at the top. Press Ctrl+K or Cmd+K to jump anywhere.',
    link: '/guides/overview',
    cta: 'Overview and palette',
    icon: 'overview',
  },
  {
    title: 'Aspire AppHosts and resource graph',
    description:
      'Start, stop, discover, and scaffold .NET 11 AppHosts. Inspect resources as a nested table or an interactive dependency graph.',
    link: '/guides/resources',
    cta: 'Resources and graph',
    icon: 'resources',
  },
  {
    title: 'Live logs, traces, and metrics',
    description:
      'Follow console output and OpenTelemetry structured logs, open distributed trace waterfalls, and chart metrics across time windows.',
    link: '/guides/traces',
    cta: 'Telemetry guides',
    icon: 'traces',
  },
  {
    title: 'Full Docker containers and Compose',
    description:
      'Run containers, read live logs, execute shell commands, inspect masked environment variables, and control Compose stacks.',
    link: '/guides/containers',
    cta: 'Containers guide',
    icon: 'containers',
  },
  {
    title: 'Images, volumes, and networks',
    description:
      'Pull and tag images, inspect Dockerfile layers, measure disk usage, connect containers to networks, and prune with clear previews.',
    link: '/guides/images',
    cta: 'Images guide',
    icon: 'images',
  },
  {
    title: 'Built in the open, easy to read',
    description:
      'Four Rust crates drawn on the GPU with Rune. The UI never runs IO, backends never touch the UI, and nothing phones home.',
    link: '/architecture/overview',
    cta: 'How it works',
    icon: 'architecture',
  },
]
</script>

<template>
  <div class="inn-home">
    <section class="inn-hero">
      <div class="inn-hero-brand">
        <img
          class="inn-hero-icon"
          :src="withBase('/icon.svg')"
          alt="Innovate app icon"
          width="48"
          height="48"
        />
        <span class="inn-hero-eyebrow">Rust &middot; Rune &middot; .NET 11+ &middot; Docker</span>
      </div>

      <h1>Your Aspire apps and everything Docker, in one native window.</h1>

      <p class="inn-hero-lead">
        Innovate puts the .NET Aspire dashboard and a full Docker manager side by side. Follow a
        failing request from its trace, to its logs, to the container behind it, with no embedded
        browser, no account, and no telemetry.
      </p>

      <div class="inn-hero-actions">
        <a class="inn-btn inn-btn-primary" :href="withBase('/start/what-is-innovate')">Start here</a>
        <a class="inn-btn inn-btn-secondary" :href="withBase('/start/install')">Install</a>
        <a class="inn-btn inn-btn-secondary" :href="withBase('/architecture/overview')">How it works</a>
      </div>

      <div class="inn-hero-shot">
        <AppScreenshot
          name="overview"
          alt="Innovate Overview page showing active issues in Needs attention, the running Shop Aspire AppHost, Docker CPU and memory charts, busiest containers, and disk usage"
          eager
        />
      </div>
    </section>

    <section class="inn-features-section" aria-labelledby="what-it-does">
      <h2 id="what-it-does" class="inn-features-heading">What is in the window</h2>
      <div class="inn-features">
        <a
          v-for="item in features"
          :key="item.link"
          class="inn-feature-card"
          :href="withBase(item.link)"
        >
          <div class="inn-feature-head">
            <span class="inn-feature-icon" aria-hidden="true">
              <svg v-if="item.icon === 'overview'" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <rect x="3" y="3" width="7" height="7" rx="1" />
                <rect x="14" y="3" width="7" height="7" rx="1" />
                <rect x="14" y="14" width="7" height="7" rx="1" />
                <rect x="3" y="14" width="7" height="7" rx="1" />
              </svg>
              <svg v-else-if="item.icon === 'resources'" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <circle cx="5" cy="12" r="2.5" />
                <circle cx="19" cy="6" r="2.5" />
                <circle cx="19" cy="18" r="2.5" />
                <path d="M7.3 11 16.7 7" />
                <path d="M7.3 13 16.7 17" />
              </svg>
              <svg v-else-if="item.icon === 'traces'" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <path d="M3 6h10" />
                <path d="M7 12h14" />
                <path d="M11 18h8" />
              </svg>
              <svg v-else-if="item.icon === 'containers'" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <path d="M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z" />
                <path d="m3.3 7 8.7 5 8.7-5" />
                <path d="M12 22V12" />
              </svg>
              <svg v-else-if="item.icon === 'images'" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <path d="m12 2 9 5-9 5-9-5 9-5Z" />
                <path d="m3 12 9 5 9-5" />
                <path d="m3 17 9 5 9-5" />
              </svg>
              <svg v-else width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <path d="m8 6-6 6 6 6" />
                <path d="m16 6 6 6-6 6" />
              </svg>
            </span>
            <h3>{{ item.title }}</h3>
          </div>
          <p>{{ item.description }}</p>
          <span class="inn-feature-link">{{ item.cta }} &rarr;</span>
        </a>
      </div>
    </section>

    <section class="inn-pillars" aria-label="Design principles">
      <div class="inn-pillar">
        <h3>Either tool works alone</h3>
        <p>
          Use Innovate with Docker only, Aspire only, or both together. Try every page without
          installing either one by running <code>innovate --demo</code>.
        </p>
      </div>
      <div class="inn-pillar">
        <h3>Asks before deleting</h3>
        <p>
          Removing containers, images, volumes, networks, or Compose stacks explains what will be
          lost and waits for confirmation.
        </p>
      </div>
      <div class="inn-pillar">
        <h3>Local and private</h3>
        <p>
          Innovate talks only to your local Docker Engine, Aspire CLI, and AppHost dashboard.
          Secrets are stripped from logs and error messages.
        </p>
      </div>
    </section>
  </div>
</template>
