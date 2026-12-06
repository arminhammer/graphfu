# Architecture

How a request flows through the system.

```mermaid
flowchart LR
  client([Client]) --> lb{{Load balancer}}
  subgraph app [Application]
    lb --> web1[Web 1] & web2[Web 2]
    web1 & web2 --> cache[(Cache)]
    web1 & web2 --> queue[/Jobs/]
  end
  queue --> worker[Worker] --> db[(Database)]
```

Anything after the first diagram is ignored.
