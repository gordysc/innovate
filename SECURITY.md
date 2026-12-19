# Security

Report a vulnerability [privately on GitHub](https://github.com/gordysc/innovate/security/advisories/new),
not in a public issue. Only the latest release gets fixes.

Innovate controls Docker, which is as good as root on most machines. These are the promises it makes:

- It talks to your Docker engine, the `aspire`, `dotnet` and `docker` commands, and the dashboard of
  an AppHost you're running. It has no telemetry and no accounts.
- Self-signed certificates are accepted only from loopback addresses.
- Dashboard tokens, API keys, registry credentials and sensitive environment variables aren't logged or saved.
- Links open only when they're `http` or `https`.
