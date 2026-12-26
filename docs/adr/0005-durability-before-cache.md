# ADR-0005: Establish storage durability before advanced caching

- Status: Accepted
- Date: 2026-12-26

## Context
Caching and write batching can improve performance but can introduce stale reads, lost writes, ordering errors and difficult recovery if durability is undefined.

## Decision
Validate direct backing/overlay writes, flush semantics, journaling and crash recovery before persistent write cache or aggressive batching. Begin cache work with bounded read caching.

## Options
Aggressive write-back cache first: rejected. Conservative durable writes followed by measured optimization: selected.

## Consequences
Early benchmarks may be modest. Storage API must explicitly carry flush/FUA/order semantics. Cache must be disposable unless a separately specified persistent-cache design protects acknowledged writes.

## Validation
Inject faults at every transaction boundary, compare recovered state with acknowledged-write log, and repeat after each cache change.
