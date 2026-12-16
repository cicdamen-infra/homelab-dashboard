# Volumes belong to an App through their claim's owner chain, too

A **Volume** belongs to the **App** whose Argo CD Application lists its PersistentVolumeClaim in its status, or whose listed resources the claim's owner chain reaches, the same way a **Pod**'s does. The v1 spec (#3) named only the first rule. We added the second because a **Sandbox** makes its claims from `volumeClaimTemplates`: the Sandbox controller creates and owns them, so Argo CD never lists them, and under the first rule alone every agent workspace would show as unowned, which is exactly what "unowned" is meant to flag as data left behind.

## Consequences

Any claim whose owner chain reaches an App's resource is that App's, not only a Sandbox's. A namespace alone still never links anything to an App.
