# ADR-0004: Start with a modular monolith

- Status: Accepted
- Date: 2026-12-26

## Context
RustDisk has multiple protocol/storage subsystems, but separate deployed services too early add operations complexity and cross-process failure modes.

## Decision
Start with one deployable server organized into focused internal modules/crates. Preserve control-plane/data-plane boundaries. Split processes only when isolation, scaling or security evidence justifies it.

## Options
Microservices from day one: rejected as premature. One unstructured binary: rejected for poor ownership and testability. Modular monolith: selected.

## Consequences
Define internal interfaces, bounded queues, clear resource ownership and independent module tests. Keep management/database work off critical storage I/O.

## Validation
Architecture review and load tests must show management/monitoring do not block critical storage operations.
