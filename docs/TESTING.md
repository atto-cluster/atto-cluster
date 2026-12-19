# Testing

This repo is qualified by a Rust contract model plus an Atto fixture, per
the mandatory language policy in README.md: Rust and Atto are the only
implementation and testing languages, negative cases are required, skipped
cases never count as passing, and runs record exact revisions and outcomes.

## How to run

```bash
cargo test --all-targets
```

The CI contract workflow (`.github/workflows/contract.yml`) runs the same
command on every push and pull request.

## Rust contract model — `tests/model.rs`

A std-only model of the ledger stage contract: identity and incarnation
fencing, ambiguity instead of assumed failure, and monotonic stages under
interleaved facts. Each rule carries a positive and a negative case:

- `identity_survives_restart_and_stale_incarnation_is_fenced` — a restart
  keeps logical identity; a stale incarnation cannot overwrite a newer one.
- `timeout_is_ambiguous_never_failed_by_assumption` — a timeout records
  Ambiguous; only a late fact resolves it.
- `unknown_actor_is_not_an_ambiguity` — a fact about an unknown actor is
  not silently turned into ambiguity.
- `seeded_interleavings_keep_stages_monotonic` — seeded interleavings
  never regress a stage: Stale terminal, Stale/Ambiguous always
  overwrite, late Processing resolves Ambiguous, otherwise monotonic.

Seeded tests use a deterministic LCG so a failure is replayable from the
same seed.

## Atto fixture — `atto/cluster.atto`

The same rules expressed in Atto. Marked NOT_EXECUTED: the Atto backend
for this repo is not yet verified, so the fixture is a written contract,
not a passing test, until a backend runs it. Outcomes will be recorded
here with the exact revision.

## Qualification areas

README.md names: cross-repository release compatibility and end-to-end
failure recovery. Covered today by the fencing and monotonicity cases;
the remaining gaps are tracked as issues in this repo.
