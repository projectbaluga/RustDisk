# Contributing to RustDisk

RustDisk is in planning and proof-of-concept stage. First priority is correctness, clarity and evidence—not feature count.

## Before contributing
1. Read README and ROADMAP.
2. Review relevant PRD/SRS/architecture documents.
3. Check ADRs before proposing architecture changes.
4. Open an issue/design note for significant work.
5. Review dependency and bundled-artifact licensing.

## Engineering rules
- Keep changes focused and reviewable.
- Add tests for behavior changes and bug fixes.
- Add property/fault tests for critical storage code.
- Never commit passwords, tokens, private keys, signing material or real client data.
- Do not claim production readiness without acceptance evidence.
- Do not weaken flush/durability behavior to improve benchmarks.
- Keep normal-client writes away from immutable base images.
- Document tested Windows/firmware/hardware versions.
- Run formatting, lint, tests and dependency/license checks before merge.

## Architecture changes
Changes to protocols, image formats, journaling, durability, host support or security boundaries require an ADR in docs/adr. Explain context, options, decision, consequences and validation.

## Pull requests
Include problem, proposed change, scope/non-goals, tests/results, performance impact, compatibility impact, security/data-integrity considerations, docs updates and related issue/ADR.

## Branching
main: reviewed stable state. develop: integration once implementation begins. feature/name: feature work. fix/name: bug fixes. release/version: stabilization. hotfix/name: urgent fixes.

Do not force-push shared branches or bypass review/required checks once branch protection is configured.
