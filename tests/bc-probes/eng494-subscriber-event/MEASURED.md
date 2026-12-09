# ENG-494: a procedure that is both an event subscriber and an IntegrationEvent

Measured 2026-12-08 on BC 28.4, the kraken Linux sidecar (`http://bc`, instance `BC`, tenant `default`), alc 18.0.41
(`src/Probe.al`, compiled clean with only the System 28.0 package; app 1.0.0.0), test codeunit 71765, run through
bc-dev's `bcdev_test_run` (each test reports through `Error('MEASURED ...')`, so all are red by design). Not yet run
on Windows or online (ENG-234).

`P494 Pub.OnA` is an IntegrationEvent. `P494 Both.OnB` subscribes to `OnA` and is itself an IntegrationEvent (the
event attribute closest to the routine); `P494 Both2.OnB2` is the same with the attributes in the other order.
`P494 Sub` subscribes `A` to `OnA` (the control), `H` to `OnB` and `H2` to `OnB2`; each subscriber logs a tag.
`P494 PPub.OnP(var X: Integer)` is subscribed to by `P494 PBoth.OnQ(var X: Integer)`, which is also an event, with
subscriber `P494 PSub.Q` (logs `Q` and the `X` it got, then sets `X := 99`); `PBoth.CallDirect` calls `OnQ`.

| Test | Result |
|---|---|
| `T01_RaiseA`: raise `OnA`, read the log | `hits=H;H2;A;`: `OnB` and `OnB2` ran as `OnA`'s subscribers, and running them raised their own events (`H`, `H2`), in both attribute orders; the control `A` ran too |
| `T02_CallDirect`: `X := 7`, call `OnQ` directly | `hits=Q7; x=99`: a direct call raises the event, and the subscriber's `var` write comes back to the caller |
| `T03_PassThrough`: `X := 5`, raise `OnP` | `hits=Q5; x=99`: run as `OnP`'s subscriber, `OnQ` raises its own event with `OnP`'s argument, and `Q`'s write reaches `OnP`'s raiser |

Compile-time (alc 18.0.41): such a procedure cannot have a body: a statement in it is `AL0286: The event 'OnB'
can't contain code`. alc writes both attributes into the package's `SymbolReference.json`, in source order.

For the engine: such a procedure is both a subscriber (an edge from `OnA`) and an event declaration (with its own
subscribers), whatever the attribute order, and it is a transparent relay: raising the outer event raises the inner
one with the same arguments, and the inner subscribers' `var` writes reach the outer raiser. A direct call raises it
like any event. The model keeps one kind per routine, and `ir_walk::ir_routine_kind` makes it the subscriber
(ENG-494: `ModelRoutine::declares_event` answers "is this an event").
