# ADR-0003: Use raw image backing for the first storage prototype

- Status: Accepted for prototype; not a final product-format decision
- Date: 2026-12-26

## Context
A proprietary image container adds format, migration, integrity and recovery complexity before basic iSCSI/block behavior is proven.

## Decision
Use raw disk image files as initial backing. Keep block API independent of backing format. Revisit a native container only when requirements and measurements justify it.

## Options
Proprietary container immediately: rejected for prototype. Raw image: selected for transparency/interoperability. Existing third-party format: may be evaluated after license and compatibility review.

## Consequences
Raw files do not provide COW, journal, snapshots or durability guarantees by themselves. Image identity/version belongs in the catalog, not filenames. Native format migration must include export/import and recovery tools.

## Validation
Test raw image read/write, capacity, alignment, flush and Windows host I/O.
