<!-- Coding conventions for Nephos, Strata, and their shared contracts. -->

# Nephos × Strata coding standard

This standard applies to the separate `nephos-platform` and `strata` repositories. Each has its own CI and release cycle. See the [CI plan](CI.md) for release coordination.

## Organize around features and ownership

- Give each module one clear responsibility. Keep a feature's types, behavior, and tests close enough to change together.
- Keep entry points thin. HTTP and gRPC handlers decode requests, check access, call the owning module, and translate results. CLI commands and dashboard routes delegate behavior in the same way.
- Keep module interfaces small. Export the types and operations callers need. Keep internal helpers private, and make dependencies explicit at the point where components are assembled.
- Extract a shared module when callers need the same behavior and have a clear owner for it. Keep feature-specific helpers inside the feature.

| Repository | Owns |
| --- | --- |
| `nephos-platform` | Cloud policy, accounts, projects, quotas, placement, desired state, public OpenAPI contract, dashboard, and Nephos CLI |
| `strata` | `stratad`, `stratactl`, cluster membership, local reconciliation, infrastructure execution, and the versioned `strata.v1` Protobuf contract |

Nephos reaches node operations through Strata's contract. Strata runs independently of the Nephos process and database. Put policy and validation in the owning backend so that every entry point follows the same rules.

## Maintain the cross-repo contract

- Change `strata.v1` in `strata`. Keep existing Protobuf field numbers stable and reserve removed field names and numbers. Generate Nephos client bindings from its pinned Strata release.
- For changes that span both repos, preserve compatibility with the current caller while the new Strata release ships. Link the related PRs and upgrade the Nephos pin after compatibility checks pass.

## Start each file with a short comment

Every hand-authored file that supports comments starts with one or two lines explaining its purpose. Mention what the file owns or which boundary it serves if that helps a reader find their way. Place the comment after a required shebang, encoding declaration, or license header. Update it when the file's responsibility changes.

```rust
//! Reconciles the persisted workload spec with the local runtime.
```

```typescript
// Renders the node interface picker and its loading and error states.
```

```sql
-- Stores activation attempts and their committed outcomes.
```

Use the native comment syntax for Protobuf, scripts, configuration, and Markdown. For strict JSON, binary assets, and generated formats that cannot carry a header, document ownership in the nearest README or generator source.

Inside a file, comment on why an invariant, ordering requirement, or workaround exists. Keep the code readable enough that the normal path explains itself.

## Keep code and changes easy to follow

- Use names from the design. Include units where values could be ambiguous, as in `lease_ms` and `size_bytes`.
- Keep each function focused and keep the normal path easy to trace. Extract a function when its name explains a distinct job.
- Put dependencies and fallible operations in view. In Rust, use typed errors where callers need to distinguish outcomes, and add context when propagating I/O failures. Keep blocking work off async executor threads.
- In the dashboard, keep data access and shared state separate from the components that render them. Keep loading, empty, error, and success states visible in the feature's code.
- Give anything that can partially fail a clear owner for cleanup and recovery. For retries and concurrent mutations, define when work commits and how callers recognize a repeated request.
- Edit OpenAPI and SQL in the repo that owns the API or store. Regenerate derived artifacts after a contract change, and review changes through the actual caller or entry point.

## Verification in CI

- Each repo's CI gates merges on formatting, linting, and relevant tests. Contract changes also check schema and generated artifacts where applicable.
- Strata CI checks Protobuf compatibility against the released contract. Nephos CI tests against its pinned Strata release and checks candidate releases before merging a pin update.
- Use the same commands locally when iterating on a failure. Cover applicable failure, retry, and recovery cases when changing stateful operations.
- Keep changes focused so reviewers can trace a feature from its entry point through the module that owns it.

## Strata data access

Use the typed [strata-store](../crates/strata-store/src/lib.rs) API. Keep database drivers, SQL, connections, row decoding and transactions inside its private SQLite adapter. Add typed operations in the owning feature module and test with the shipped schema. Keep schema sources and verification tools in `database/`.

Open `NodeStore` for local node.db operations. A node snapshot reads identity and inventory in one transaction. Only open `ClusterStore` for an existing control-node raft.db. Its snapshot is local diagnostic data and cannot establish leadership or grant permission to write. Cluster mutations belong to the Raft apply path.
