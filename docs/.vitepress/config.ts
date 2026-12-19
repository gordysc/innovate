import { defineConfig } from 'vitepress'

export default defineConfig({
  lang: 'en-US',
  title: 'Innovate',
  description: 'A native desktop app for .NET Aspire and Docker, written in Rust.',
  base: '/innovate/',
  cleanUrls: true,
  lastUpdated: true,

  head: [
    ['link', { rel: 'icon', type: 'image/svg+xml', href: '/innovate/icon.svg' }],
  ],

  themeConfig: {
    logo: '/icon.svg',
    siteTitle: 'Innovate',

    nav: [
      { text: 'Start here', link: '/start/what-is-innovate', activeMatch: '^/start/' },
      { text: 'Guides', link: '/guides/overview', activeMatch: '^/guides/' },
      { text: 'How it works', link: '/architecture/overview', activeMatch: '^/architecture/' },
      { text: 'Contributing', link: '/contributing/setup', activeMatch: '^/contributing/' },
      { text: 'Help', link: '/help/troubleshooting', activeMatch: '^/help/' },
    ],

    sidebar: [
      {
        text: 'Start here',
        items: [
          { text: 'What Innovate is', link: '/start/what-is-innovate' },
          { text: 'Install', link: '/start/install' },
          { text: 'First run and demo mode', link: '/start/first-run' },
        ],
      },
      {
        text: 'Guides',
        items: [
          { text: 'Overview and command palette', link: '/guides/overview' },
          { text: 'AppHosts', link: '/guides/apphosts' },
          { text: 'Resources and graph', link: '/guides/resources' },
          { text: 'Console and structured logs', link: '/guides/logs' },
          { text: 'Traces', link: '/guides/traces' },
          { text: 'Metrics', link: '/guides/metrics' },
          { text: 'Containers', link: '/guides/containers' },
          { text: 'Compose', link: '/guides/compose' },
          { text: 'Images', link: '/guides/images' },
          { text: 'Volumes and networks', link: '/guides/volumes-and-networks' },
          { text: 'Settings', link: '/guides/settings' },
        ],
      },
      {
        text: 'How it works',
        items: [
          { text: 'Architecture', link: '/architecture/overview' },
          { text: 'Commands, events, and operations', link: '/architecture/commands-and-events' },
          { text: 'The Docker backend', link: '/architecture/docker-backend' },
          { text: 'The Aspire backend', link: '/architecture/aspire-backend' },
          { text: 'The UI and Rune', link: '/architecture/ui' },
          { text: 'Security and privacy', link: '/architecture/security' },
        ],
      },
      {
        text: 'Contributing',
        items: [
          { text: 'Set up', link: '/contributing/setup' },
          { text: 'Demo mode and snapshots', link: '/contributing/demo-and-snapshots' },
          { text: 'Add a page', link: '/contributing/add-a-page' },
          { text: 'Testing', link: '/contributing/testing' },
          { text: 'Releases', link: '/contributing/releases' },
        ],
      },
      {
        text: 'Help',
        items: [
          { text: 'Troubleshooting', link: '/help/troubleshooting' },
          { text: 'Questions', link: '/help/questions' },
        ],
      },
    ],

    search: {
      provider: 'local',
    },

    editLink: {
      pattern: 'https://github.com/gordysc/innovate/edit/main/docs/:path',
      text: 'Edit this page on GitHub',
    },

    socialLinks: [
      { icon: 'github', link: 'https://github.com/gordysc/innovate' },
    ],

    footer: {
      message: 'Released under the MIT License. Not affiliated with Docker, Inc. or Microsoft.',
      copyright: 'Innovate documentation',
    },

    outline: {
      level: [2, 3],
    },
  },
})
