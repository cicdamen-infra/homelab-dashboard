# Homelab Dashboard

A status overview of the homelab: what is running on it, what it consumes, and how hot the hardware gets.

## Language

### What is observed

**Machine**:
A physical computer in the homelab; today there is exactly one, `homelab`.
_Avoid_: Server, box, host (when meaning the hardware)

**Node**:
A **Machine** in its role as a member of the k3s cluster.
_Avoid_: Machine (when talking about the cluster's view)

**App**:
One Argo CD Application: the unit the dashboard lists as "something running". An **App** groups the **Pods** it deploys, possibly across several namespaces.
_Avoid_: Service, workload, project, deployment

**Pod**:
A running Kubernetes pod belonging to an **App**; the level you drill into below an **App**.
_Avoid_: Container (a Pod can hold several)

**VM**:
A virtual machine running on a **Machine** outside the cluster, such as Home Assistant (`haos`); listed beside the **Apps** as something running, but not an **App**.
_Avoid_: Guest, domain, App

**Sandbox**:
A coding agent environment from the `coding-agents` **App**; shown like any other **Pod**, with no special treatment.

### What is measured

**Usage**:
How much CPU, memory, network or disk I/O a **Machine**, an **App** or a **VM** takes up at a moment in time.
_Avoid_: Load, consumption (ambiguous with power)

**Storage**:
How much space is used and free, on each filesystem of a **Machine** and in each **Volume**, along with what is filling it (images, **Volumes**, logs, other).
_Avoid_: Disk (alone), space

**Volume**:
A persistent volume holding data, belonging to the **App** that deployed it; a Volume no **App** owns is _unowned_.
_Avoid_: PVC, PV, disk

**Drive Health**:
A drive's own report of its condition: wear, power-on hours and media errors.
_Avoid_: SMART (the mechanism, not the concept)

**Temperature**:
A heat reading from a sensor on a **Machine**, such as a CPU core or the SSD.
_Avoid_: Heat, temp

**Power Estimate**:
The CPU package's own report of its electrical draw. It is not the wall-socket draw of the **Machine**.
_Avoid_: Power usage, wattage (implies a wall measurement)

**Status**:
An **App**'s Argo CD sync and health state, such as Synced/Healthy or OutOfSync/Degraded.
_Avoid_: State, health (alone)

**Level**:
How worrying a shown value is: Normal, Amber or Red. A value turns Amber or Red past a threshold fixed in code (such as a filesystem 80% full), or is Red outright for a state that is wrong (an **App** not Synced and Healthy, a **VM** not running).
_Avoid_: Severity, alert (nothing is sent), status (that is an **App**'s)

### What is shown

**Headline**:
The row at the top of the overview with the few values that say whether anything is wrong and how close the **Machine** is to its limits: CPU, memory, `/` full, CPU **Temperature**, SSD life, **Apps** healthy and **VMs** running. Each cell shows its **Level** and links to its section.
_Avoid_: Summary, KPIs, at a glance

### History

**Series**:
The history of one numeric value of one subject (the **Machine**, an **App**, a **Pod**, a **Volume** or a **VM**), such as the **Machine**'s CPU **Usage**. Raw readings are kept for 24 hours, then averaged into 1-minute points kept for 7 days. Every Series gets a 24-hour sparkline on the overview, inside a meter when it is a share or has a limit, otherwise inside a tile.
_Avoid_: Metric (that is the key of a Series within its subject), time series
