# CoreKarma Linux provider

Start with **PROVIDER-DOCKER.md** in this directory. Use a verified kit that
matches the Linux host and Docker engine. Workload images and host runtime
qualification come separately from the operator.

## Features

- Stage a native CPU supervisor from the bundled image.
- Limit who can use the machine, its workloads, resources and sharing hours.
- Poll over an authenticated outbound connection and exchange results on a
  private LAN.
- Renew the machine certificate automatically while the provider is running.
- Inspect activity, pause new jobs, drain for maintenance or stop work locally.
- Use the **Provider CLI** and **Provider MCP** tables in PROVIDER-DOCKER.md
  to check permissions and confirm what happened after each action.

The service runs approved CPU workloads on a qualified host. GPU execution
is disabled. Use the separate desktop kit to submit jobs and collect results.
